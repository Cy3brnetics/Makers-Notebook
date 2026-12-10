//! Hard-coded Wolfi templates, rendered deterministically from typed params.
//!
//! Every app template is multi-stage: a `cgr.dev/chainguard/wolfi-base`
//! build stage with the toolchain, then a final stage on
//! `cgr.dev/chainguard/static` (or `glibc-dynamic` for dynamically linked
//! Rust) holding only what runs: for interpreted stacks, a runtime root
//! filesystem staged with `apk add --root` (no shell, no apk-tools, no npm or
//! pip), with the apk database kept so scanners see every package. The final
//! user is always `65532:65532`, commands are exec form, labels are
//! `org.opencontainers.image.*`, and a `.dockerignore` comes with each.
//!
//! Base images render as `image:latest` until the user pins them (see
//! [`crate::pin`]): pass the digests in [`Pins`] and they render as
//! `image:latest@sha256:…`. Params are validated so nothing a caller passes
//! can add an instruction, a shell expansion or a secret.

use crate::render::{render as render_tpl, Vars};
use crate::sandbox::SandboxStack;
use crate::util::{json_array, safe_abs_path, safe_rel_path, secret_name};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::LazyLock;

pub const WOLFI_BASE: &str = "cgr.dev/chainguard/wolfi-base:latest";
pub const STATIC: &str = "cgr.dev/chainguard/static:latest";
pub const GLIBC_DYNAMIC: &str = "cgr.dev/chainguard/glibc-dynamic:latest";
/// Every base image a template can use (what [`Pins`] can pin).
pub const IMAGES: &[&str] = &[WOLFI_BASE, STATIC, GLIBC_DYNAMIC];

pub const DEFAULT_NODE: u8 = 24;
pub const DEFAULT_PYTHON: &str = "3.13";
pub const DEFAULT_RUST: &str = "1.100";
pub const DEFAULT_GO: &str = "1.26";

/// Image reference (as in [`IMAGES`]) → `sha256:…` digest.
pub type Pins = BTreeMap<String, String>;

const NODE_TPL: &str = include_str!("../templates/node.Dockerfile");
const PYTHON_TPL: &str = include_str!("../templates/python.Dockerfile");
const RUST_TPL: &str = include_str!("../templates/rust.Dockerfile");
const GO_TPL: &str = include_str!("../templates/go.Dockerfile");
const STATIC_TPL: &str = include_str!("../templates/static-site.Dockerfile");
const CADDY_TPL: &str = include_str!("../templates/static-site.Caddyfile");
const BUN_TPL: &str = include_str!("../templates/bun.Dockerfile");
const DENO_TPL: &str = include_str!("../templates/deno.Dockerfile");
const SANDBOX_TPL: &str = include_str!("../templates/sandbox.Dockerfile");
const IGNORE_TPL: &str = include_str!("../templates/dockerignore");
const APKO_TPL: &str = include_str!("../templates/apko.yaml");
const MELANGE_TPL: &str = include_str!("../templates/melange.yaml");

// ------------------------------------------------------------------- ids

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TemplateId {
    Node,
    Python,
    Rust,
    Go,
    StaticSite,
    Bun,
    Deno,
    SandboxBase,
    SandboxPython,
    SandboxNode,
    SandboxRust,
    SandboxGo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TemplateKind {
    /// A project's production image.
    App,
    /// A toolchain image the sandbox runs commands in.
    Sandbox,
}

impl TemplateId {
    pub fn all() -> &'static [TemplateId] {
        use TemplateId::*;
        &[Node, Python, Rust, Go, StaticSite, Bun, Deno, SandboxBase, SandboxPython, SandboxNode, SandboxRust, SandboxGo]
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            TemplateId::Node => "node",
            TemplateId::Python => "python",
            TemplateId::Rust => "rust",
            TemplateId::Go => "go",
            TemplateId::StaticSite => "static-site",
            TemplateId::Bun => "bun",
            TemplateId::Deno => "deno",
            TemplateId::SandboxBase => "sandbox-base",
            TemplateId::SandboxPython => "sandbox-python",
            TemplateId::SandboxNode => "sandbox-node",
            TemplateId::SandboxRust => "sandbox-rust",
            TemplateId::SandboxGo => "sandbox-go",
        }
    }

    pub fn parse(s: &str) -> Option<TemplateId> {
        TemplateId::all().iter().copied().find(|t| t.as_str() == s)
    }

    pub fn kind(&self) -> TemplateKind {
        if self.sandbox_stack().is_some() {
            TemplateKind::Sandbox
        } else {
            TemplateKind::App
        }
    }

    pub fn sandbox_stack(&self) -> Option<SandboxStack> {
        match self {
            TemplateId::SandboxBase => Some(SandboxStack::Base),
            TemplateId::SandboxPython => Some(SandboxStack::Python),
            TemplateId::SandboxNode => Some(SandboxStack::Node),
            TemplateId::SandboxRust => Some(SandboxStack::Rust),
            TemplateId::SandboxGo => Some(SandboxStack::Go),
            _ => None,
        }
    }

    pub fn for_sandbox(stack: SandboxStack) -> TemplateId {
        match stack {
            SandboxStack::Base => TemplateId::SandboxBase,
            SandboxStack::Python => TemplateId::SandboxPython,
            SandboxStack::Node => TemplateId::SandboxNode,
            SandboxStack::Rust => TemplateId::SandboxRust,
            SandboxStack::Go => TemplateId::SandboxGo,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParamError {
    #[error("{field}: {message}")]
    Invalid { field: String, message: String },
    #[error("{0} has no declarative (apko) variant; its Dockerfile is the cleaner path")]
    NoDeclarative(String),
    #[error("template error: {0}")]
    Template(String),
}

fn invalid(field: &str, message: impl Into<String>) -> ParamError {
    ParamError::Invalid { field: field.to_string(), message: message.into() }
}

// ---------------------------------------------------------------- params

/// Image metadata, used for labels and the header comment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Meta {
    /// Image name: lowercase letters, digits, `.`, `_`, `-`.
    pub name: String,
    /// One line of free text (empty: a default per template).
    pub description: String,
    /// `org.opencontainers.image.source`, an http(s) URL.
    pub source: Option<String>,
    /// SPDX expression for `org.opencontainers.image.licenses`.
    pub licenses: Option<String>,
    /// One line added to the header comment.
    pub note: Option<String>,
}

impl Default for Meta {
    fn default() -> Self {
        Meta { name: "app".into(), description: String::new(), source: None, licenses: None, note: None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodePackageManager {
    #[default]
    Npm,
    Pnpm,
}

/// A frontend built in its own stage and copied next to the app (the UI
/// builder's frontend + Express pairs: the server serves `../web/dist`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrontendBuild {
    /// Folder of the frontend's package.json, relative to the build context.
    pub dir: String,
    pub script: String,
    /// Build output folder inside `dir`.
    pub output: String,
    pub package_manager: NodePackageManager,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NodeParams {
    pub meta: Meta,
    /// Wolfi `nodejs-<major>`: an even release, e.g. 22, 24, 26.
    pub node_major: u8,
    pub package_manager: NodePackageManager,
    /// Folder with package.json relative to the build context (None: the root).
    pub app_dir: Option<String>,
    /// Arguments to node, e.g. `["server.js"]`.
    pub entry: Vec<String>,
    /// An npm script run after installing (dev dependencies are pruned afterwards).
    pub build_script: Option<String>,
    pub frontend: Option<FrontendBuild>,
    /// Add build-base and Python to the build stage for node-gyp.
    pub native_addons: bool,
    /// Dependencies whose install scripts may run (npm 12 and pnpm 11 block
    /// them by default), e.g. `["better-sqlite3"]`. Everything else stays blocked.
    pub allow_scripts: Vec<String>,
    pub port: Option<u16>,
    /// Path probed by the HEALTHCHECK (any answer below 500 is healthy).
    pub health_path: Option<String>,
    pub env: BTreeMap<String, String>,
    /// A folder owned by nonroot and declared as a VOLUME, e.g. `/data`.
    pub data_dir: Option<String>,
}

impl Default for NodeParams {
    fn default() -> Self {
        NodeParams {
            meta: Meta::default(),
            node_major: DEFAULT_NODE,
            package_manager: NodePackageManager::Npm,
            app_dir: None,
            entry: vec!["server.js".into()],
            build_script: None,
            frontend: None,
            native_addons: false,
            allow_scripts: vec![],
            port: Some(3000),
            health_path: Some("/".into()),
            env: BTreeMap::new(),
            data_dir: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PythonInstaller {
    #[default]
    Uv,
    Pip,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum PythonDeps {
    /// `pip install -r <file>` (uv or pip).
    Requirements { file: String },
    /// The project itself (pyproject.toml): `uv sync` (respecting uv.lock) or `pip install .`.
    Project,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum PythonEntry {
    /// `python -m <module> <args>`
    Module {
        module: String,
        #[serde(default)]
        args: Vec<String>,
    },
    /// `python <path> <args>`
    Script {
        path: String,
        #[serde(default)]
        args: Vec<String>,
    },
    /// A console script installed in the venv, e.g. `uvicorn`.
    Command {
        program: String,
        #[serde(default)]
        args: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PythonParams {
    pub meta: Meta,
    /// Wolfi `python-<x.y>`, e.g. "3.12", "3.13", "3.14".
    pub python: String,
    pub installer: PythonInstaller,
    pub deps: PythonDeps,
    pub entry: PythonEntry,
    /// build-base and python headers in the build stage, for sdists with C code.
    pub compilers: bool,
    pub port: Option<u16>,
    pub health_path: Option<String>,
    pub env: BTreeMap<String, String>,
    pub data_dir: Option<String>,
    /// Files the app writes next to its code (e.g. `app.db`): each becomes a
    /// symlink into `data_dir`, so the code stays read-only.
    pub data_links: Vec<String>,
}

impl Default for PythonParams {
    fn default() -> Self {
        PythonParams {
            meta: Meta::default(),
            python: DEFAULT_PYTHON.into(),
            installer: PythonInstaller::Uv,
            deps: PythonDeps::Requirements { file: "requirements.txt".into() },
            entry: PythonEntry::Script { path: "app.py".into(), args: vec![] },
            compilers: false,
            port: Some(8000),
            health_path: Some("/".into()),
            env: BTreeMap::new(),
            data_dir: None,
            data_links: vec![],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RustLinkage {
    /// glibc with `crt-static`, on cgr.dev/chainguard/static.
    #[default]
    Static,
    /// Dynamically linked, on cgr.dev/chainguard/glibc-dynamic.
    Glibc,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RustParams {
    pub meta: Meta,
    /// Wolfi `rust-<x.y>`, e.g. "1.100".
    pub rust: String,
    pub linkage: RustLinkage,
    pub bin: String,
    /// `--package` for workspaces.
    pub package: Option<String>,
    pub args: Vec<String>,
    pub port: Option<u16>,
    /// Exec-form HEALTHCHECK command, e.g. `["/usr/local/bin/app", "healthcheck"]`.
    pub health_cmd: Option<Vec<String>>,
    pub env: BTreeMap<String, String>,
    pub data_dir: Option<String>,
    /// Files or folders from the build context the binary reads at run time
    /// (seed data, templates, migrations): copied read-only to /app, which
    /// becomes the working directory.
    pub assets: Vec<String>,
}

impl Default for RustParams {
    fn default() -> Self {
        RustParams { meta: Meta::default(), rust: DEFAULT_RUST.into(), linkage: RustLinkage::Static, bin: "app".into(), package: None, args: vec![], port: Some(8080), health_cmd: None, env: BTreeMap::new(), data_dir: None, assets: vec![] }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GoParams {
    pub meta: Meta,
    /// Wolfi `go-<x.y>`, e.g. "1.26".
    pub go: String,
    /// `.` or `./cmd/<name>`.
    pub main_package: String,
    pub bin: String,
    pub args: Vec<String>,
    pub port: Option<u16>,
    pub health_cmd: Option<Vec<String>>,
    pub env: BTreeMap<String, String>,
    pub data_dir: Option<String>,
    /// Files or folders the binary reads at run time, copied read-only to /app.
    pub assets: Vec<String>,
}

impl Default for GoParams {
    fn default() -> Self {
        GoParams { meta: Meta::default(), go: DEFAULT_GO.into(), main_package: ".".into(), bin: "app".into(), args: vec![], port: Some(8080), health_cmd: None, env: BTreeMap::new(), data_dir: None, assets: vec![] }
    }
}

/// A Node build whose output folder is the site.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteBuild {
    pub node_major: u8,
    pub package_manager: NodePackageManager,
    pub script: String,
    pub output: String,
}

/// Requests under `path` go to `upstream` (e.g. `/api` → `api:8000`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiProxy {
    pub path: String,
    pub upstream: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StaticSiteParams {
    pub meta: Meta,
    /// Folder with the site when there is no build (`.` for the context root).
    pub site_dir: String,
    pub build: Option<SiteBuild>,
    /// Unknown paths serve /index.html (client-side routing).
    pub spa: bool,
    pub port: u16,
    pub api_proxy: Option<ApiProxy>,
}

impl Default for StaticSiteParams {
    fn default() -> Self {
        StaticSiteParams { meta: Meta::default(), site_dir: ".".into(), build: None, spa: false, port: 8080, api_proxy: None }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BunParams {
    pub meta: Meta,
    pub entry: String,
    pub build_script: Option<String>,
    pub port: Option<u16>,
    pub health_path: Option<String>,
    pub env: BTreeMap<String, String>,
    pub data_dir: Option<String>,
}

impl Default for BunParams {
    fn default() -> Self {
        BunParams { meta: Meta::default(), entry: "index.ts".into(), build_script: None, port: Some(3000), health_path: Some("/".into()), env: BTreeMap::new(), data_dir: None }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DenoParams {
    pub meta: Meta,
    pub entry: String,
    /// Deno permission flags (`--allow-net`, `--allow-read=/app`, `--deny-…`).
    pub permissions: Vec<String>,
    pub port: Option<u16>,
    pub health_path: Option<String>,
    pub env: BTreeMap<String, String>,
    pub data_dir: Option<String>,
}

impl Default for DenoParams {
    fn default() -> Self {
        DenoParams {
            meta: Meta::default(),
            entry: "main.ts".into(),
            permissions: vec!["--allow-net".into(), "--allow-env".into(), "--allow-read=/app".into()],
            port: Some(8000),
            health_path: Some("/".into()),
            env: BTreeMap::new(),
            data_dir: None,
        }
    }
}

/// A sandbox toolchain image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SandboxImageParams {
    pub stack: SandboxStack,
    pub python: String,
    pub node_major: u8,
    pub rust: String,
    pub go: String,
    /// build-base (and headers) for native extensions.
    pub compilers: bool,
    pub extra_packages: Vec<String>,
}

impl Default for SandboxImageParams {
    fn default() -> Self {
        SandboxImageParams { stack: SandboxStack::Base, python: DEFAULT_PYTHON.into(), node_major: DEFAULT_NODE, rust: DEFAULT_RUST.into(), go: DEFAULT_GO.into(), compilers: false, extra_packages: vec![] }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "template", rename_all = "kebab-case")]
pub enum TemplateParams {
    Node(NodeParams),
    Python(PythonParams),
    Rust(RustParams),
    Go(GoParams),
    StaticSite(StaticSiteParams),
    Bun(BunParams),
    Deno(DenoParams),
    Sandbox(SandboxImageParams),
}

impl TemplateParams {
    pub fn defaults(id: TemplateId) -> TemplateParams {
        match id {
            TemplateId::Node => TemplateParams::Node(NodeParams::default()),
            TemplateId::Python => TemplateParams::Python(PythonParams::default()),
            TemplateId::Rust => TemplateParams::Rust(RustParams::default()),
            TemplateId::Go => TemplateParams::Go(GoParams::default()),
            TemplateId::StaticSite => TemplateParams::StaticSite(StaticSiteParams::default()),
            TemplateId::Bun => TemplateParams::Bun(BunParams::default()),
            TemplateId::Deno => TemplateParams::Deno(DenoParams::default()),
            other => TemplateParams::Sandbox(SandboxImageParams { stack: other.sandbox_stack().unwrap_or(SandboxStack::Base), ..SandboxImageParams::default() }),
        }
    }

    pub fn id(&self) -> TemplateId {
        match self {
            TemplateParams::Node(_) => TemplateId::Node,
            TemplateParams::Python(_) => TemplateId::Python,
            TemplateParams::Rust(_) => TemplateId::Rust,
            TemplateParams::Go(_) => TemplateId::Go,
            TemplateParams::StaticSite(_) => TemplateId::StaticSite,
            TemplateParams::Bun(_) => TemplateId::Bun,
            TemplateParams::Deno(_) => TemplateId::Deno,
            TemplateParams::Sandbox(s) => TemplateId::for_sandbox(s.stack),
        }
    }
}

// --------------------------------------------------------------- catalog

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TemplateInfo {
    pub id: TemplateId,
    pub name: &'static str,
    pub summary: &'static str,
    pub kind: TemplateKind,
    pub builder_image: &'static str,
    /// The default runtime base (Rust's glibc linkage uses glibc-dynamic).
    pub runtime_image: &'static str,
    /// "melange+apko" or "apko" when [`render_declarative`] supports it.
    pub declarative: Option<&'static str>,
    pub files: Vec<&'static str>,
    pub notes: &'static [&'static str],
    pub defaults: TemplateParams,
}

pub fn catalog() -> Vec<TemplateInfo> {
    let df = vec!["Dockerfile", ".dockerignore"];
    let info = |id: TemplateId, name, summary, runtime, declarative, files: Vec<&'static str>, notes| TemplateInfo { id, name, summary, kind: id.kind(), builder_image: WOLFI_BASE, runtime_image: runtime, declarative, files, notes, defaults: TemplateParams::defaults(id) };
    vec![
        info(TemplateId::Node, "Node.js", "Node.js app (npm or pnpm): dependencies built on Wolfi, run on static with only the Node runtime packages: no npm, no shell.", STATIC, None, df.clone(), &[
            "npm ci when package-lock.json exists (pnpm: --frozen-lockfile), plain install otherwise",
            "native addons: build-base and Python in the build stage only",
            "optional frontend build stage, copied next to the server (UI builder pairs)",
        ]),
        info(TemplateId::Python, "Python", "Python app with uv or pip: a venv without pip/setuptools/wheel on python-X.Y-base, run on static: no shell, no package manager.", STATIC, None, df.clone(), &[
            "requirements.txt or the pyproject project (uv.lock respected)",
            "data_links make files the app writes beside its code into links to the data volume",
        ]),
        info(TemplateId::Rust, "Rust", "Rust binary built with Wolfi's rust: static (glibc crt-static) on static, or dynamic on glibc-dynamic.", STATIC, Some("melange+apko"), df.clone(), &[
            "Wolfi ships no musl toolchain, so 'static' means glibc with crt-static",
            "pick glibc linkage if the app needs NSS modules, iconv or dlopen",
            "no HEALTHCHECK unless you give health_cmd (the image has no HTTP client)",
        ]),
        info(TemplateId::Go, "Go", "Go binary with CGO off and GOTOOLCHAIN=local, on static.", STATIC, Some("melange+apko"), df.clone(), &[
            "no HEALTHCHECK unless you give health_cmd (the image has no HTTP client)",
        ]),
        info(TemplateId::StaticSite, "Static site", "Static files served by Wolfi's Caddy on static, with an optional Node build, SPA fallback and /api reverse proxy.", STATIC, Some("melange+apko"), vec!["Dockerfile", ".dockerignore", "Caddyfile"], &[
            "Caddy admin API and automatic HTTPS are off; terminate TLS in front",
            "no HEALTHCHECK: the image has no HTTP client",
        ]),
        info(TemplateId::Bun, "Bun", "Bun app: dependencies installed with Wolfi's bun, run on static with only bun and glibc.", STATIC, None, df.clone(), &[]),
        info(TemplateId::Deno, "Deno", "Deno app: dependencies cached at build time, run --cached-only on static with Deno's permission flags.", STATIC, None, df.clone(), &[]),
        info(TemplateId::SandboxBase, "Sandbox: shell", "Wolfi with busybox, bash and git, for scripts.", WOLFI_BASE, Some("apko"), vec!["Dockerfile"], &[]),
        info(TemplateId::SandboxPython, "Sandbox: Python", "Wolfi with Python, pip and uv, for tests and scripts.", WOLFI_BASE, Some("apko"), vec!["Dockerfile"], &[]),
        info(TemplateId::SandboxNode, "Sandbox: Node.js", "Wolfi with Node.js, npm and pnpm, for tests and scripts.", WOLFI_BASE, Some("apko"), vec!["Dockerfile"], &[]),
        info(TemplateId::SandboxRust, "Sandbox: Rust", "Wolfi with Rust and build-base, for cargo check/test.", WOLFI_BASE, Some("apko"), vec!["Dockerfile"], &[]),
        info(TemplateId::SandboxGo, "Sandbox: Go", "Wolfi with Go, for go vet/test.", WOLFI_BASE, Some("apko"), vec!["Dockerfile"], &[]),
    ]
}

// ---------------------------------------------------------------- output

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RenderedFile {
    /// Relative to the folder the image is built from.
    pub path: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Rendered {
    pub template: TemplateId,
    pub files: Vec<RenderedFile>,
    /// Base images used, unpinned names, in first-use order.
    pub images: Vec<String>,
    pub notes: Vec<String>,
}

impl Rendered {
    pub fn file(&self, path: &str) -> Option<&str> {
        self.files.iter().find(|f| f.path == path).map(|f| f.text.as_str())
    }

    /// The Dockerfile (empty for declarative renders).
    pub fn dockerfile(&self) -> &str {
        self.file("Dockerfile").unwrap_or("")
    }
}

// ------------------------------------------------------------ validation

static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9._-]{0,62}$").expect("regex"));
static SCRIPT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9:._-]{0,63}$").expect("regex"));
static HEALTH_PATH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^/[A-Za-z0-9._~/-]{0,200}$").expect("regex"));
static ENV_KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]{0,63}$").expect("regex"));
static ARG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9._:/=@,+%-]{1,200}$").expect("regex"));
static NPM_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(@[a-z0-9][a-z0-9._-]{0,63}/)?[a-z0-9][a-z0-9._-]{0,127}$").expect("regex"));
static PKG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9.+_-]{0,63}$").expect("regex"));
static PROGRAM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$").expect("regex"));
static MODULE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_.]{0,127}$").expect("regex"));
static CRATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$").expect("regex"));
static PY_VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^3\.\d{1,2}$").expect("regex"));
static RUST_VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^1\.\d{2,3}$").expect("regex"));
static GO_VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^1\.\d{2}$").expect("regex"));
static SOURCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^https?://[A-Za-z0-9._~:/?#@!&'()*+,;=%-]{1,300}$").expect("regex"));
static LICENSES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9.+() -]{1,100}$").expect("regex"));
static UPSTREAM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9.-]{0,62}:\d{1,5}$").expect("regex"));
static API_PATH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^/[A-Za-z0-9._-]{1,63}$").expect("regex"));
static DENO_PERM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^--(allow|deny)-(net|env|read|write|sys)(=[A-Za-z0-9._:/,@*-]{1,200})?$").expect("regex"));
static FILE_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$").expect("regex"));

fn check(field: &str, ok: bool, msg: &str) -> Result<(), ParamError> {
    if ok {
        Ok(())
    } else {
        Err(invalid(field, msg))
    }
}

fn one_line(field: &str, v: &str, max: usize) -> Result<(), ParamError> {
    check(field, v.chars().count() <= max && !v.chars().any(char::is_control), &format!("one line of at most {max} characters"))
}

fn check_meta(m: &Meta) -> Result<(), ParamError> {
    check("meta.name", NAME.is_match(&m.name), "lowercase letters, digits, '.', '_' or '-', starting with a letter or digit")?;
    one_line("meta.description", &m.description, 300)?;
    if let Some(s) = &m.source {
        check("meta.source", SOURCE.is_match(s), "an http(s) URL without spaces or quotes")?;
    }
    if let Some(l) = &m.licenses {
        check("meta.licenses", LICENSES.is_match(l), "an SPDX expression")?;
    }
    if let Some(n) = &m.note {
        one_line("meta.note", n, 300)?;
    }
    Ok(())
}

fn check_port(field: &str, p: Option<u16>) -> Result<(), ParamError> {
    check(field, p != Some(0), "a port from 1 to 65535")
}

fn check_env(env: &BTreeMap<String, String>, reserved: &[&str]) -> Result<(), ParamError> {
    for (k, v) in env {
        let field = format!("env.{k}");
        check(&field, ENV_KEY.is_match(k), "letters, digits and '_', not starting with a digit")?;
        check(&field, !reserved.contains(&k.as_str()), "the template sets this one")?;
        check(&field, !secret_name(k), "looks like a secret; ENV is stored in the image. Pass it at run time instead")?;
        check(&field, crate::util::secret_kinds(v).is_empty(), "the value looks like a credential; pass it at run time instead")?;
        check(&field, v.len() <= 1000 && !v.chars().any(|c| c.is_control() || c == '$' || c == '`'), "one line, no '$' or '`'")?;
    }
    Ok(())
}

fn check_abs(field: &str, v: &Option<String>) -> Result<(), ParamError> {
    if let Some(p) = v {
        check(field, safe_abs_path(p), "an absolute path like /data (letters, digits, '._-/')")?;
    }
    Ok(())
}

fn check_rel(field: &str, v: &str, allow_dot: bool) -> Result<(), ParamError> {
    check(field, safe_rel_path(v, allow_dot), "a relative path inside the project, without '..'")
}

fn check_args(field: &str, args: &[String]) -> Result<(), ParamError> {
    for a in args {
        check(field, ARG.is_match(a), "arguments use letters, digits and ._:/=@,+%- only")?;
    }
    Ok(())
}

fn check_health(field: &str, p: &Option<String>) -> Result<(), ParamError> {
    if let Some(p) = p {
        check(field, HEALTH_PATH.is_match(p), "a path like /healthz")?;
    }
    Ok(())
}

fn check_health_cmd(field: &str, c: &Option<Vec<String>>) -> Result<(), ParamError> {
    if let Some(c) = c {
        check(field, !c.is_empty() && safe_abs_path(&c[0]), "an exec-form command starting with an absolute path")?;
        check_args(field, &c[1..])?;
    }
    Ok(())
}

fn check_node_major(field: &str, n: u8) -> Result<(), ParamError> {
    check(field, (20..=40).contains(&n) && n.is_multiple_of(2), "an even Node.js release from 20 to 40")
}

fn check_pins(pins: &Pins) -> Result<(), ParamError> {
    for (img, d) in pins {
        check(&format!("pins.{img}"), crate::pin::is_digest(d), "a sha256:<64 hex> digest")?;
    }
    Ok(())
}

// --------------------------------------------------------------- helpers

fn image(r: &str, pins: &Pins) -> String {
    match pins.get(r) {
        Some(d) => format!("{r}@{d}"),
        None => r.to_string(),
    }
}

/// A double-quoted Dockerfile value: `\`, `"` and `$` escaped.
fn quote(v: &str) -> String {
    format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"").replace('$', "\\$"))
}

/// `KW k="v" \` + aligned continuation lines.
fn instr(kw: &str, pairs: &[(String, String)]) -> String {
    let pad = " ".repeat(kw.len() + 1);
    pairs.iter().enumerate().map(|(i, (k, v))| if i == 0 { format!("{kw} {k}={}", quote(v)) } else { format!("{pad}{k}={}", quote(v)) }).collect::<Vec<_>>().join(" \\\n")
}

fn labels(meta: &Meta, id: TemplateId, default_desc: &str, runtime: &str, pins: &Pins) -> String {
    let mut p: Vec<(String, String)> = vec![
        ("org.opencontainers.image.title".into(), meta.name.clone()),
        ("org.opencontainers.image.description".into(), if meta.description.is_empty() { default_desc.to_string() } else { meta.description.clone() }),
    ];
    if let Some(s) = &meta.source {
        p.push(("org.opencontainers.image.source".into(), s.clone()));
    }
    if let Some(l) = &meta.licenses {
        p.push(("org.opencontainers.image.licenses".into(), l.clone()));
    }
    p.push(("org.opencontainers.image.base.name".into(), runtime.to_string()));
    if let Some(d) = pins.get(runtime) {
        p.push(("org.opencontainers.image.base.digest".into(), d.clone()));
    }
    p.push(("dev.makersnotebook.template".into(), id.as_str().to_string()));
    instr("LABEL", &p)
}

/// ENV with the template's fixed values first, then the user's (sorted).
fn env_block(fixed: Vec<(&str, String)>, user: &BTreeMap<String, String>) -> String {
    let mut p: Vec<(String, String)> = fixed.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    p.extend(user.iter().map(|(k, v)| (k.clone(), v.clone())));
    if p.is_empty() {
        String::new()
    } else {
        instr("ENV", &p)
    }
}

fn sorted(mut v: Vec<String>) -> String {
    v.sort();
    v.dedup();
    v.join(" ")
}

fn run_args(port: Option<u16>, name: &str, data_dir: &Option<String>) -> String {
    let mut s = String::new();
    if let Some(p) = port {
        s.push_str(&format!("-p {p}:{p} "));
    }
    if let Some(d) = data_dir {
        s.push_str(&format!("-v {name}-data:{d} "));
    }
    s
}

fn rootfs_data_cmd(data_dir: &Option<String>) -> String {
    match data_dir {
        Some(d) => format!(" \\\n && mkdir -p /rootfs{d} \\\n && chown 65532:65532 /rootfs{d}"),
        None => String::new(),
    }
}

fn http_probe_js(port: u16, path: &str) -> String {
    format!("fetch('http://127.0.0.1:'+(process.env.PORT||{port})+'{path}').then(r=>process.exit(r.status<500?0:1),()=>process.exit(1))")
}

fn base_vars(meta: &Meta, id: TemplateId, builder: &str, runtime: &str, default_desc: &str, pins: &Pins) -> Vars {
    let mut v = Vars::new();
    v.insert("title", meta.name.clone());
    v.insert("template", id.as_str().to_string());
    v.insert("builder_image", image(builder, pins));
    v.insert("runtime_image", image(runtime, pins));
    v.insert("labels", labels(meta, id, default_desc, runtime, pins));
    v.insert("note", meta.note.clone().unwrap_or_default());
    v
}

fn tpl(text: &str, vars: &Vars) -> Result<String, ParamError> {
    render_tpl(text, vars).map_err(|e| ParamError::Template(e.0))
}

fn ignore_file(id: TemplateId) -> Result<RenderedFile, ParamError> {
    let mut v = Vars::new();
    v.insert("template", id.as_str().to_string());
    Ok(RenderedFile { path: ".dockerignore".into(), text: tpl(IGNORE_TPL, &v)? })
}

fn set_port_health(v: &mut Vars, port: Option<u16>, health: Option<String>) {
    v.insert("port", port.map(|p| p.to_string()).unwrap_or_default());
    v.insert("healthcheck", health.unwrap_or_default());
}

fn finish(id: TemplateId, dockerfile: String, extra: Vec<RenderedFile>, images: &[&str], notes: Vec<String>) -> Result<Rendered, ParamError> {
    let mut files = vec![RenderedFile { path: "Dockerfile".into(), text: dockerfile }];
    files.extend(extra);
    if id.kind() == TemplateKind::App {
        files.push(ignore_file(id)?);
    }
    Ok(Rendered { template: id, files, images: images.iter().map(|s| s.to_string()).collect(), notes })
}

// ----------------------------------------------------------------- render

/// Render a template's files. `pins` maps image references from [`IMAGES`]
/// to digests; unpinned images render as their `:latest` tag.
pub fn render(params: &TemplateParams, pins: &Pins) -> Result<Rendered, ParamError> {
    check_pins(pins)?;
    match params {
        TemplateParams::Node(p) => node(p, pins),
        TemplateParams::Python(p) => python(p, pins),
        TemplateParams::Rust(p) => rust(p, pins),
        TemplateParams::Go(p) => go(p, pins),
        TemplateParams::StaticSite(p) => static_site(p, pins),
        TemplateParams::Bun(p) => bun(p, pins),
        TemplateParams::Deno(p) => deno(p, pins),
        TemplateParams::Sandbox(p) => sandbox(p, pins),
    }
}

struct NodeInstall {
    manifests: String,
    cache: &'static str,
    install: String,
    build: Option<String>,
}

fn node_install(pm: NodePackageManager, dir: &str, prod: bool, script: Option<&str>, allow: &[String]) -> NodeInstall {
    let pre = if dir.is_empty() { String::new() } else { format!("{dir}/") };
    match pm {
        NodePackageManager::Npm => {
            let mut flags = if prod { " --omit=dev --no-audit --no-fund".to_string() } else { " --no-audit --no-fund".to_string() };
            // npm 12 refuses --allow-scripts on the command line for a project
            // install; a private userconfig file is the accepted place.
            let mut setup = String::new();
            if !allow.is_empty() {
                setup = format!("echo 'allow-scripts={}' > /tmp/npm-allow \\\n && ", allow.join(","));
                flags = format!(" --userconfig /tmp/npm-allow{flags}");
            }
            NodeInstall {
                manifests: format!("{pre}package.json {pre}package-lock.json*"),
                cache: "/root/.npm",
                install: format!("{setup}if [ -f package-lock.json ]; then npm ci{flags}; else npm install{flags}; fi"),
                build: script.map(|s| format!("npm run {s} && npm prune --omit=dev")),
            }
        }
        NodePackageManager::Pnpm => {
            let flags = if prod { " --prod" } else { "" };
            // pnpm 11 reads build approvals from pnpm-workspace.yaml (allowBuilds);
            // a project that has one keeps its own.
            let setup = if allow.is_empty() {
                String::new()
            } else {
                let keys: String = allow.iter().map(|a| format!("  \"{a}\": true\\n")).collect();
                format!("[ -f pnpm-workspace.yaml ] || printf 'allowBuilds:\\n{keys}' > pnpm-workspace.yaml; \\\n    ")
            };
            NodeInstall {
                manifests: format!("{pre}package.json {pre}pnpm-lock.yaml* {pre}pnpm-workspace.yaml*"),
                cache: "/root/.local/share/pnpm/store",
                install: format!("{setup}if [ -f pnpm-lock.yaml ]; then pnpm install --frozen-lockfile{flags}; else pnpm install{flags}; fi"),
                build: script.map(|s| format!("pnpm run {s} && pnpm prune --prod")),
            }
        }
    }
}

fn node_packages(major: u8, pm: NodePackageManager) -> Vec<String> {
    let mut v = vec![format!("nodejs-{major}"), "npm".to_string()];
    if pm == NodePackageManager::Pnpm {
        v.push("pnpm".into());
    }
    v
}

fn node(p: &NodeParams, pins: &Pins) -> Result<Rendered, ParamError> {
    check_meta(&p.meta)?;
    check_node_major("node_major", p.node_major)?;
    if let Some(d) = &p.app_dir {
        check_rel("app_dir", d, false)?;
    }
    check("entry", !p.entry.is_empty(), "at least the script to run")?;
    check_rel("entry", &p.entry[0], false)?;
    check_args("entry", &p.entry[1..])?;
    if let Some(s) = &p.build_script {
        check("build_script", SCRIPT.is_match(s), "an npm script name")?;
    }
    for a in &p.allow_scripts {
        check("allow_scripts", NPM_NAME.is_match(a), "npm package names like better-sqlite3 or @scope/name")?;
    }
    if let Some(f) = &p.frontend {
        check_rel("frontend.dir", &f.dir, false)?;
        check_rel("frontend.output", &f.output, false)?;
        check("frontend.script", SCRIPT.is_match(&f.script), "an npm script name")?;
    }
    check_port("port", p.port)?;
    check_health("health_path", &p.health_path)?;
    check_env(&p.env, &["NODE_ENV", "PORT"])?;
    check_abs("data_dir", &p.data_dir)?;

    let id = TemplateId::Node;
    let mut v = base_vars(&p.meta, id, WOLFI_BASE, STATIC, &format!("Node.js {} app on Wolfi", p.node_major), pins);
    let dir = p.app_dir.clone().unwrap_or_default();
    let app_path = if dir.is_empty() { "/app".to_string() } else { format!("/app/{dir}") };
    let ni = node_install(p.package_manager, &dir, p.build_script.is_none(), p.build_script.as_deref(), &p.allow_scripts);
    let mut pkgs = node_packages(p.node_major, p.package_manager);
    if p.native_addons {
        pkgs.push("build-base".into());
        pkgs.push(format!("python-{DEFAULT_PYTHON}"));
    }
    v.insert("node_major", p.node_major.to_string());
    v.insert("build_packages", sorted(pkgs));
    v.insert("app_path", app_path);
    v.insert("manifests", ni.manifests);
    v.insert("cache_target", ni.cache.to_string());
    v.insert("install", ni.install);
    v.insert("app_source", if dir.is_empty() { ".".to_string() } else { format!("{dir}/") });
    v.insert("build_cmd", ni.build.unwrap_or_default());
    match &p.frontend {
        Some(f) => {
            let fi = node_install(f.package_manager, &f.dir, false, Some(&f.script), &[]);
            v.insert("frontend", "1".into());
            v.insert("frontend_packages", sorted(node_packages(p.node_major, f.package_manager)));
            v.insert("frontend_dir", f.dir.clone());
            v.insert("frontend_manifests", fi.manifests);
            v.insert("frontend_cache", fi.cache.to_string());
            v.insert("frontend_install", fi.install);
            v.insert("frontend_build", format!("{} run {}", if f.package_manager == NodePackageManager::Pnpm { "pnpm" } else { "npm" }, f.script));
            v.insert("frontend_output", f.output.clone());
        }
        None => {
            v.insert("frontend", String::new());
        }
    }
    v.insert("runtime_packages", sorted(vec!["ca-certificates-bundle".into(), format!("nodejs-{}", p.node_major), "tzdata".into(), "wolfi-baselayout".into()]));
    v.insert("data_dir_cmd", rootfs_data_cmd(&p.data_dir));
    v.insert("data_dir", p.data_dir.clone().unwrap_or_default());
    v.insert("run_args", run_args(p.port, &p.meta.name, &p.data_dir));
    let mut fixed = vec![("NODE_ENV", "production".to_string())];
    if let Some(port) = p.port {
        fixed.push(("PORT", port.to_string()));
    }
    v.insert("env", env_block(fixed, &p.env));
    let health = match (p.port, &p.health_path) {
        (Some(port), Some(path)) => Some(json_array(&["/usr/bin/node".into(), "-e".into(), http_probe_js(port, path)])),
        _ => None,
    };
    set_port_health(&mut v, p.port, health);
    let mut ep = vec!["/usr/bin/node".to_string()];
    ep.extend(p.entry.iter().cloned());
    v.insert("entrypoint", json_array(&ep));
    finish(id, tpl(NODE_TPL, &v)?, vec![], &[WOLFI_BASE, STATIC], vec![])
}

fn python(p: &PythonParams, pins: &Pins) -> Result<Rendered, ParamError> {
    check_meta(&p.meta)?;
    check("python", PY_VERSION.is_match(&p.python), "a version like 3.13")?;
    if let PythonDeps::Requirements { file } = &p.deps {
        check_rel("deps.file", file, false)?;
    }
    match &p.entry {
        PythonEntry::Module { module, args } => {
            check("entry.module", MODULE.is_match(module), "a module name like app or app.main")?;
            check_args("entry.args", args)?;
        }
        PythonEntry::Script { path, args } => {
            check_rel("entry.path", path, false)?;
            check_args("entry.args", args)?;
        }
        PythonEntry::Command { program, args } => {
            check("entry.program", PROGRAM.is_match(program), "a console script name like uvicorn")?;
            check_args("entry.args", args)?;
        }
    }
    check_port("port", p.port)?;
    check_health("health_path", &p.health_path)?;
    check_env(&p.env, &["PATH", "PYTHONDONTWRITEBYTECODE", "PYTHONUNBUFFERED", "PORT"])?;
    check_abs("data_dir", &p.data_dir)?;
    for l in &p.data_links {
        check("data_links", FILE_NAME.is_match(l), "plain file names like app.db")?;
    }
    check("data_links", p.data_links.is_empty() || p.data_dir.is_some(), "need data_dir")?;

    let id = TemplateId::Python;
    let py = &p.python;
    let mut v = base_vars(&p.meta, id, WOLFI_BASE, STATIC, &format!("Python {py} app on Wolfi"), pins);
    v.insert("python", py.clone());
    let mut pkgs = vec![format!("python-{py}")];
    let project = matches!(p.deps, PythonDeps::Project);
    let (make_venv, install, cache, mut build_env) = match p.installer {
        PythonInstaller::Uv => {
            pkgs.push("uv".into());
            let install = match &p.deps {
                PythonDeps::Requirements { file } => format!("uv pip install --python /opt/venv/bin/python -r {file}"),
                PythonDeps::Project => "if [ -f uv.lock ]; then uv sync --locked --no-dev --no-editable; else uv sync --no-dev --no-editable; fi".to_string(),
            };
            let mut env = vec![("UV_COMPILE_BYTECODE", "1".to_string()), ("UV_LINK_MODE", "copy".to_string()), ("UV_PYTHON_DOWNLOADS", "never".to_string())];
            if project {
                env.push(("UV_PROJECT_ENVIRONMENT", "/opt/venv".to_string()));
            }
            (format!("uv venv --python /usr/bin/python{py} /opt/venv"), install, "/root/.cache/uv", env)
        }
        PythonInstaller::Pip => {
            pkgs.push(format!("py{py}-pip"));
            let install = match &p.deps {
                PythonDeps::Requirements { file } => format!("python{py} -m pip --python /opt/venv/bin/python install -r {file}"),
                PythonDeps::Project => format!("python{py} -m pip --python /opt/venv/bin/python install ."),
            };
            (format!("python{py} -m venv --without-pip /opt/venv"), install, "/root/.cache/pip", vec![("PIP_DISABLE_PIP_VERSION_CHECK", "1".to_string()), ("PIP_ROOT_USER_ACTION", "ignore".to_string())])
        }
    };
    if p.compilers {
        pkgs.push("build-base".into());
        pkgs.push(format!("python-{py}-dev"));
    }
    build_env.sort();
    let pairs: Vec<(String, String)> = build_env.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    v.insert("build_env", instr("ENV", &pairs).trim_start_matches("ENV ").to_string());
    v.insert("installer", if p.installer == PythonInstaller::Uv { "uv".into() } else { "pip".into() });
    v.insert("build_packages", sorted(pkgs));
    v.insert("requirements", match &p.deps {
        PythonDeps::Requirements { file } => file.clone(),
        PythonDeps::Project => String::new(),
    });
    v.insert("cache_target", cache.to_string());
    v.insert("make_venv", make_venv);
    v.insert("install", install);
    let links: Vec<String> = match &p.data_dir {
        Some(d) => p.data_links.iter().map(|l| format!("rm -f /app/{l} && ln -s {d}/{l} /app/{l}")).collect(),
        None => vec![],
    };
    v.insert("data_links_cmd", if links.is_empty() { String::new() } else { format!("mkdir -p /app && {}", links.join(" && ")) });
    v.insert("runtime_packages", sorted(vec!["ca-certificates-bundle".into(), format!("python-{py}-base"), "tzdata".into(), "wolfi-baselayout".into()]));
    v.insert("data_dir_cmd", rootfs_data_cmd(&p.data_dir));
    v.insert("data_dir", p.data_dir.clone().unwrap_or_default());
    v.insert("run_args", run_args(p.port, &p.meta.name, &p.data_dir));
    let mut fixed = vec![("PATH", "/opt/venv/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin".to_string()), ("PYTHONDONTWRITEBYTECODE", "1".to_string()), ("PYTHONUNBUFFERED", "1".to_string())];
    if let Some(port) = p.port {
        fixed.push(("PORT", port.to_string()));
    }
    v.insert("env", env_block(fixed, &p.env));
    let health = match (p.port, &p.health_path) {
        (Some(port), Some(path)) => {
            let code = format!("import os,sys,urllib.request as u,urllib.error as e\ntry: u.urlopen('http://127.0.0.1:'+os.environ.get('PORT','{port}')+'{path}',timeout=4)\nexcept e.HTTPError as x: sys.exit(x.code>=500)\nexcept Exception: sys.exit(1)");
            Some(json_array(&["/opt/venv/bin/python".into(), "-c".into(), code]))
        }
        _ => None,
    };
    set_port_health(&mut v, p.port, health);
    let ep: Vec<String> = match &p.entry {
        PythonEntry::Module { module, args } => ["/opt/venv/bin/python".to_string(), "-m".into(), module.clone()].into_iter().chain(args.iter().cloned()).collect(),
        PythonEntry::Script { path, args } => ["/opt/venv/bin/python".to_string(), path.clone()].into_iter().chain(args.iter().cloned()).collect(),
        PythonEntry::Command { program, args } => std::iter::once(format!("/opt/venv/bin/{program}")).chain(args.iter().cloned()).collect(),
    };
    v.insert("entrypoint", json_array(&ep));
    finish(id, tpl(PYTHON_TPL, &v)?, vec![], &[WOLFI_BASE, STATIC], vec![])
}

/// The parts Rust and Go images share: one binary in /usr/local/bin.
struct Binary<'a> {
    meta: &'a Meta,
    bin: &'a str,
    args: &'a [String],
    port: Option<u16>,
    health_cmd: &'a Option<Vec<String>>,
    env: &'a BTreeMap<String, String>,
    data_dir: &'a Option<String>,
    assets: &'a [String],
}

fn check_binary(b: &Binary) -> Result<(), ParamError> {
    check_meta(b.meta)?;
    for a in b.assets {
        check_rel("assets", a, false)?;
    }
    check("bin", PROGRAM.is_match(b.bin), "a binary name")?;
    check_args("args", b.args)?;
    check_port("port", b.port)?;
    check_health_cmd("health_cmd", b.health_cmd)?;
    check_env(b.env, &["PORT"])?;
    check_abs("data_dir", b.data_dir)
}

fn binary_tail(v: &mut Vars, b: &Binary) {
    v.insert("bin", b.bin.to_string());
    v.insert("data_dir", b.data_dir.clone().unwrap_or_default());
    v.insert("run_args", run_args(b.port, &b.meta.name, b.data_dir));
    let fixed = b.port.map(|p| vec![("PORT", p.to_string())]).unwrap_or_default();
    v.insert("env", env_block(fixed, b.env));
    set_port_health(v, b.port, b.health_cmd.as_ref().map(|c| json_array(c)));
    let ep: Vec<String> = std::iter::once(format!("/usr/local/bin/{}", b.bin)).chain(b.args.iter().cloned()).collect();
    v.insert("entrypoint", json_array(&ep));
    v.insert("assets", b.assets.iter().map(|a| format!("COPY {a} /app/{a}")).collect::<Vec<_>>().join("\n"));
}

impl RustParams {
    fn binary(&self) -> Binary<'_> {
        Binary { meta: &self.meta, bin: &self.bin, args: &self.args, port: self.port, health_cmd: &self.health_cmd, env: &self.env, data_dir: &self.data_dir, assets: &self.assets }
    }
}

impl GoParams {
    fn binary(&self) -> Binary<'_> {
        Binary { meta: &self.meta, bin: &self.bin, args: &self.args, port: self.port, health_cmd: &self.health_cmd, env: &self.env, data_dir: &self.data_dir, assets: &self.assets }
    }
}

fn rust(p: &RustParams, pins: &Pins) -> Result<Rendered, ParamError> {
    check_binary(&p.binary())?;
    check("rust", RUST_VERSION.is_match(&p.rust), "a version like 1.100")?;
    check("bin", CRATE.is_match(&p.bin), "a cargo binary name")?;
    if let Some(pk) = &p.package {
        check("package", CRATE.is_match(pk), "a cargo package name")?;
    }
    let id = TemplateId::Rust;
    let runtime = if p.linkage == RustLinkage::Static { STATIC } else { GLIBC_DYNAMIC };
    let mut v = base_vars(&p.meta, id, WOLFI_BASE, runtime, &format!("Rust {} app on Wolfi", p.rust), pins);
    v.insert("rust", p.rust.clone());
    v.insert("linkage_note", if p.linkage == RustLinkage::Static { "a static binary (glibc crt-static) on cgr.dev/chainguard/static".into() } else { "dynamically linked against glibc on cgr.dev/chainguard/glibc-dynamic".into() });
    v.insert("runtime_image_name", runtime.to_string());
    let mut pkgs = vec!["build-base".to_string(), format!("rust-{}", p.rust)];
    if p.linkage == RustLinkage::Static {
        pkgs.push("glibc-dev".into());
    }
    v.insert("build_packages", sorted(pkgs));
    v.insert("rustflags", if p.linkage == RustLinkage::Static { "RUSTFLAGS=\"-C target-feature=+crt-static\" ".into() } else { String::new() });
    v.insert("package_flag", p.package.as_ref().map(|pk| format!(" --package {pk}")).unwrap_or_default());
    v.insert("data_dir_cmd", match &p.data_dir {
        Some(d) => format!("; \\\n    mkdir -p /out/rootfs{d}; \\\n    chown 65532:65532 /out/rootfs{d}"),
        None => String::new(),
    });
    binary_tail(&mut v, &p.binary());
    finish(id, tpl(RUST_TPL, &v)?, vec![], &[WOLFI_BASE, runtime], vec![])
}

fn check_go(p: &GoParams) -> Result<(), ParamError> {
    check_binary(&p.binary())?;
    check("go", GO_VERSION.is_match(&p.go), "a version like 1.26")?;
    check("main_package", p.main_package == "." || p.main_package.strip_prefix("./").is_some_and(|r| safe_rel_path(r, false)), "'.' or ./path/to/main")
}

fn go(p: &GoParams, pins: &Pins) -> Result<Rendered, ParamError> {
    check_go(p)?;
    let id = TemplateId::Go;
    let mut v = base_vars(&p.meta, id, WOLFI_BASE, STATIC, &format!("Go {} app on Wolfi", p.go), pins);
    v.insert("go", p.go.clone());
    v.insert("build_packages", sorted(vec!["git".into(), format!("go-{}", p.go)]));
    v.insert("main_package", p.main_package.clone());
    v.insert("data_dir_cmd", match &p.data_dir {
        Some(d) => format!(" \\\n && mkdir -p /out/rootfs{d} \\\n && chown 65532:65532 /out/rootfs{d}"),
        None => String::new(),
    });
    binary_tail(&mut v, &p.binary());
    finish(id, tpl(GO_TPL, &v)?, vec![], &[WOLFI_BASE, STATIC], vec![])
}

fn check_static(p: &StaticSiteParams) -> Result<(), ParamError> {
    check_meta(&p.meta)?;
    check_rel("site_dir", &p.site_dir, true)?;
    if let Some(b) = &p.build {
        check_node_major("build.node_major", b.node_major)?;
        check("build.script", SCRIPT.is_match(&b.script), "an npm script name")?;
        check_rel("build.output", &b.output, false)?;
    }
    check_port("port", Some(p.port))?;
    if let Some(a) = &p.api_proxy {
        check("api_proxy.path", API_PATH.is_match(&a.path), "a path like /api")?;
        check("api_proxy.upstream", UPSTREAM.is_match(&a.upstream), "host:port, e.g. api:8000")?;
    }
    Ok(())
}

fn caddyfile(p: &StaticSiteParams) -> Result<String, ParamError> {
    let mut c = Vars::new();
    c.insert("title", p.meta.name.clone());
    c.insert("port", p.port.to_string());
    c.insert("spa", if p.spa { "1".into() } else { String::new() });
    c.insert("api_proxy", if p.api_proxy.is_some() { "1".into() } else { String::new() });
    c.insert("api_path", p.api_proxy.as_ref().map(|a| a.path.clone()).unwrap_or_default());
    c.insert("api_upstream", p.api_proxy.as_ref().map(|a| a.upstream.clone()).unwrap_or_default());
    tpl(CADDY_TPL, &c)
}

fn static_site(p: &StaticSiteParams, pins: &Pins) -> Result<Rendered, ParamError> {
    check_static(p)?;
    let id = TemplateId::StaticSite;
    let mut v = base_vars(&p.meta, id, WOLFI_BASE, STATIC, "Static site served by Caddy on Wolfi", pins);
    v.insert("port", p.port.to_string());
    v.insert("site_dir", p.site_dir.clone());
    match &p.build {
        Some(b) => {
            let ni = node_install(b.package_manager, "", false, None, &[]);
            v.insert("build", "1".into());
            v.insert("node_major", b.node_major.to_string());
            v.insert("build_packages", sorted(node_packages(b.node_major, b.package_manager)));
            v.insert("manifests", ni.manifests);
            v.insert("cache_target", ni.cache.to_string());
            v.insert("install", ni.install);
            v.insert("build_cmd", format!("{} run {}", if b.package_manager == NodePackageManager::Pnpm { "pnpm" } else { "npm" }, b.script));
            v.insert("output", b.output.clone());
        }
        None => {
            for k in ["build", "node_major", "build_packages", "manifests", "cache_target", "install", "build_cmd", "output"] {
                v.insert(k, String::new());
            }
        }
    }
    v.insert("runtime_packages", sorted(vec!["ca-certificates-bundle".into(), "caddy".into(), "tzdata".into(), "wolfi-baselayout".into()]));
    v.insert("env", env_block(vec![("XDG_CONFIG_HOME", "/tmp/caddy".into()), ("XDG_DATA_HOME", "/tmp/caddy".into())], &BTreeMap::new()));
    let caddy = RenderedFile { path: "Caddyfile".into(), text: caddyfile(p)? };
    finish(id, tpl(STATIC_TPL, &v)?, vec![caddy], &[WOLFI_BASE, STATIC], vec![])
}

fn bun(p: &BunParams, pins: &Pins) -> Result<Rendered, ParamError> {
    check_meta(&p.meta)?;
    check_rel("entry", &p.entry, false)?;
    if let Some(s) = &p.build_script {
        check("build_script", SCRIPT.is_match(s), "a script name")?;
    }
    check_port("port", p.port)?;
    check_health("health_path", &p.health_path)?;
    check_env(&p.env, &["NODE_ENV", "PORT"])?;
    check_abs("data_dir", &p.data_dir)?;
    let id = TemplateId::Bun;
    let mut v = base_vars(&p.meta, id, WOLFI_BASE, STATIC, "Bun app on Wolfi", pins);
    let lock = "[ -f bun.lock ] || [ -f bun.lockb ]";
    let prod = if p.build_script.is_none() { " --production" } else { "" };
    v.insert("build_packages", "bun".into());
    v.insert("install", format!("if {lock}; then bun install --frozen-lockfile{prod}; else bun install{prod}; fi"));
    v.insert("build_cmd", p.build_script.as_ref().map(|s| format!("bun run {s} && rm -rf node_modules && if {lock}; then bun install --frozen-lockfile --production; else bun install --production; fi")).unwrap_or_default());
    v.insert("runtime_packages", sorted(vec!["bun".into(), "ca-certificates-bundle".into(), "tzdata".into(), "wolfi-baselayout".into()]));
    v.insert("data_dir_cmd", rootfs_data_cmd(&p.data_dir));
    v.insert("data_dir", p.data_dir.clone().unwrap_or_default());
    v.insert("run_args", run_args(p.port, &p.meta.name, &p.data_dir));
    let mut fixed = vec![("NODE_ENV", "production".to_string())];
    if let Some(port) = p.port {
        fixed.push(("PORT", port.to_string()));
    }
    v.insert("env", env_block(fixed, &p.env));
    let health = match (p.port, &p.health_path) {
        (Some(port), Some(path)) => Some(json_array(&["/usr/bin/bun".into(), "-e".into(), http_probe_js(port, path)])),
        _ => None,
    };
    set_port_health(&mut v, p.port, health);
    v.insert("entrypoint", json_array(&["/usr/bin/bun".into(), "run".into(), p.entry.clone()]));
    finish(id, tpl(BUN_TPL, &v)?, vec![], &[WOLFI_BASE, STATIC], vec![])
}

fn deno(p: &DenoParams, pins: &Pins) -> Result<Rendered, ParamError> {
    check_meta(&p.meta)?;
    check_rel("entry", &p.entry, false)?;
    for perm in &p.permissions {
        check("permissions", DENO_PERM.is_match(perm), "--allow-/--deny- net, env, read, write or sys, optionally =list")?;
    }
    check_port("port", p.port)?;
    check_health("health_path", &p.health_path)?;
    check_env(&p.env, &["DENO_DIR", "DENO_NO_UPDATE_CHECK", "PORT"])?;
    check_abs("data_dir", &p.data_dir)?;
    let id = TemplateId::Deno;
    let mut v = base_vars(&p.meta, id, WOLFI_BASE, STATIC, "Deno app on Wolfi", pins);
    v.insert("entry", p.entry.clone());
    v.insert("permissions", if p.permissions.is_empty() { "none".into() } else { p.permissions.join(" ") });
    v.insert("build_packages", "deno".into());
    v.insert("runtime_packages", sorted(vec!["ca-certificates-bundle".into(), "deno".into(), "tzdata".into(), "wolfi-baselayout".into()]));
    v.insert("data_dir_cmd", rootfs_data_cmd(&p.data_dir));
    v.insert("data_dir", p.data_dir.clone().unwrap_or_default());
    v.insert("run_args", run_args(p.port, &p.meta.name, &p.data_dir));
    let mut fixed = vec![("DENO_DIR", "/deno-dir".to_string()), ("DENO_NO_UPDATE_CHECK", "1".to_string())];
    if let Some(port) = p.port {
        fixed.push(("PORT", port.to_string()));
    }
    v.insert("env", env_block(fixed, &p.env));
    let health = match (p.port, &p.health_path) {
        (Some(port), Some(path)) => {
            let code = format!("const r=await fetch('http://127.0.0.1:'+(Deno.env.get('PORT')||'{port}')+'{path}').catch(()=>null);Deno.exit(r&&r.status<500?0:1)");
            Some(json_array(&["/usr/bin/deno".into(), "eval".into(), code]))
        }
        _ => None,
    };
    set_port_health(&mut v, p.port, health);
    let ep: Vec<String> = ["/usr/bin/deno".to_string(), "run".into(), "--cached-only".into()].into_iter().chain(p.permissions.iter().cloned()).chain(std::iter::once(p.entry.clone())).collect();
    v.insert("entrypoint", json_array(&ep));
    finish(id, tpl(DENO_TPL, &v)?, vec![], &[WOLFI_BASE, STATIC], vec![])
}

/// Packages and cache folders of a sandbox image.
pub(crate) fn sandbox_parts(p: &SandboxImageParams) -> Result<(Vec<String>, Vec<&'static str>), ParamError> {
    check("python", PY_VERSION.is_match(&p.python), "a version like 3.13")?;
    check_node_major("node_major", p.node_major)?;
    check("rust", RUST_VERSION.is_match(&p.rust), "a version like 1.100")?;
    check("go", GO_VERSION.is_match(&p.go), "a version like 1.26")?;
    for x in &p.extra_packages {
        check("extra_packages", PKG.is_match(x), "Wolfi package names")?;
    }
    let mut pkgs = vec!["bash".to_string(), "git".to_string()];
    let caches: Vec<&'static str> = match p.stack {
        SandboxStack::Base => vec![],
        SandboxStack::Python => {
            pkgs.extend([format!("python-{}", p.python), format!("py{}-pip", p.python), "uv".into()]);
            if p.compilers {
                pkgs.extend(["build-base".into(), format!("python-{}-dev", p.python)]);
            }
            vec!["/cache/pip", "/cache/uv", "/cache/venv"]
        }
        SandboxStack::Node => {
            pkgs.extend([format!("nodejs-{}", p.node_major), "npm".into(), "pnpm".into()]);
            if p.compilers {
                pkgs.extend(["build-base".into(), format!("python-{DEFAULT_PYTHON}")]);
            }
            vec!["/cache/npm", "/cache/pnpm"]
        }
        SandboxStack::Rust => {
            pkgs.extend(["build-base".into(), format!("rust-{}", p.rust)]);
            vec!["/cache/cargo", "/cache/target"]
        }
        SandboxStack::Go => {
            pkgs.push(format!("go-{}", p.go));
            if p.compilers {
                pkgs.push("build-base".into());
            }
            vec!["/cache/go", "/cache/go-build"]
        }
    };
    pkgs.extend(p.extra_packages.iter().cloned());
    pkgs.sort();
    pkgs.dedup();
    Ok((pkgs, caches))
}

fn sandbox(p: &SandboxImageParams, pins: &Pins) -> Result<Rendered, ParamError> {
    let (pkgs, caches) = sandbox_parts(p)?;
    let id = TemplateId::for_sandbox(p.stack);
    let stack = p.stack.as_str();
    let mut v = Vars::new();
    v.insert("stack", stack.to_string());
    v.insert("base_image", image(WOLFI_BASE, pins));
    v.insert("packages", pkgs.join(" "));
    v.insert("cache_dirs", caches.iter().map(|c| format!(" {c}")).collect::<String>());
    let mut labels: Vec<(String, String)> = vec![
        ("org.opencontainers.image.title".into(), format!("mn-sandbox-{stack}")),
        ("org.opencontainers.image.description".into(), format!("Maker's Notebook sandbox: {stack} toolchain on Wolfi")),
        ("org.opencontainers.image.base.name".into(), WOLFI_BASE.into()),
    ];
    if let Some(d) = pins.get(WOLFI_BASE) {
        labels.push(("org.opencontainers.image.base.digest".into(), d.clone()));
    }
    labels.push(("dev.makersnotebook.sandbox.image".into(), stack.into()));
    labels.push(("dev.makersnotebook.template".into(), id.as_str().into()));
    v.insert("labels", instr("LABEL", &labels));
    finish(id, tpl(SANDBOX_TPL, &v)?, vec![], &[WOLFI_BASE], vec![])
}

// ------------------------------------------------------------ declarative

fn yaml_list(items: &[String], indent: usize) -> String {
    let pad = " ".repeat(indent);
    items.iter().map(|i| format!("{pad}- {i}")).collect::<Vec<_>>().join("\n")
}

fn yaml_map(items: &[(String, String)], indent: usize) -> String {
    let pad = " ".repeat(indent);
    items.iter().map(|(k, v)| format!("{pad}{k}: {}", serde_json::to_string(v).unwrap_or_default())).collect::<Vec<_>>().join("\n")
}

fn yaml_paths(dirs: &[&str]) -> String {
    dirs.iter().map(|d| format!("  - path: {d}\n    type: directory\n    uid: 65532\n    gid: 65532\n    permissions: 0o755")).collect::<Vec<_>>().join("\n")
}

fn annotations(meta: &Meta, id: TemplateId, default_desc: &str) -> String {
    let mut a: Vec<(String, String)> = vec![
        ("org.opencontainers.image.title".into(), meta.name.clone()),
        ("org.opencontainers.image.description".into(), if meta.description.is_empty() { default_desc.into() } else { meta.description.clone() }),
    ];
    if let Some(s) = &meta.source {
        a.push(("org.opencontainers.image.source".into(), s.clone()));
    }
    if let Some(l) = &meta.licenses {
        a.push(("org.opencontainers.image.licenses".into(), l.clone()));
    }
    a.push(("dev.makersnotebook.template".into(), id.as_str().into()));
    yaml_map(&a, 2)
}

struct Apko<'a> {
    meta: &'a Meta,
    id: TemplateId,
    desc: String,
    hint: Vec<String>,
    local: bool,
    packages: Vec<String>,
    paths: Vec<&'a str>,
    work_dir: Option<String>,
    env: Vec<(String, String)>,
    entrypoint: Option<String>,
}

fn apko(a: Apko) -> Result<RenderedFile, ParamError> {
    let mut v = Vars::new();
    v.insert("title", a.meta.name.clone());
    v.insert("template", a.id.as_str().to_string());
    v.insert("build_hint", a.hint.iter().map(|h| format!("#   {h}")).collect::<Vec<_>>().join("\n"));
    v.insert("local_repo", if a.local { "1".into() } else { String::new() });
    v.insert("packages", yaml_list(&a.packages, 4));
    v.insert("paths", yaml_paths(&a.paths));
    v.insert("work_dir", a.work_dir.unwrap_or_default());
    let mut env = vec![("PATH".to_string(), "/usr/sbin:/sbin:/usr/bin:/bin".to_string())];
    env.extend(a.env);
    v.insert("environment", yaml_map(&env, 2));
    v.insert("entrypoint", a.entrypoint.unwrap_or_default());
    v.insert("annotations", annotations(a.meta, a.id, &a.desc));
    Ok(RenderedFile { path: "apko.yaml".into(), text: tpl(APKO_TPL, &v)? })
}

fn melange(meta: &Meta, id: TemplateId, desc: &str, packages: Vec<String>, pipeline: &[String], strip: bool, network_note: &str) -> Result<RenderedFile, ParamError> {
    let mut v = Vars::new();
    v.insert("title", meta.name.clone());
    v.insert("template", id.as_str().to_string());
    v.insert("description", serde_json::to_string(if meta.description.is_empty() { desc } else { &meta.description }).unwrap_or_default());
    v.insert("license", serde_json::to_string(meta.licenses.as_deref().unwrap_or("NOASSERTION")).unwrap_or_default());
    let mut pk = packages;
    pk.sort();
    pk.dedup();
    v.insert("build_packages", yaml_list(&pk, 6));
    v.insert("pipeline", pipeline.iter().map(|l| format!("      {l}")).collect::<Vec<_>>().join("\n"));
    v.insert("strip", if strip { "1".into() } else { String::new() });
    v.insert("network_note", if network_note.is_empty() { String::new() } else { format!("# {network_note}") });
    Ok(RenderedFile { path: "melange.yaml".into(), text: tpl(MELANGE_TPL, &v)? })
}

fn env_pairs(port: Option<u16>, env: &BTreeMap<String, String>) -> Vec<(String, String)> {
    let mut e: Vec<(String, String)> = port.map(|p| vec![("PORT".to_string(), p.to_string())]).unwrap_or_default();
    e.extend(env.iter().map(|(k, v)| (k.clone(), v.clone())));
    e
}

fn app_hint(name: &str) -> Vec<String> {
    vec![
        "melange keygen".into(),
        "melange build melange.yaml --source-dir . --signing-key melange.rsa --arch x86_64".into(),
        format!("apko build apko.yaml {name}:latest {name}.tar --keyring-append melange.rsa.pub --arch x86_64"),
        format!("docker load < {name}.tar"),
    ]
}

/// The apko (and melange) files for templates where a declarative build is
/// the cleaner path: Go, Rust and static sites (the app becomes a Wolfi
/// package, the image is composed from packages) and the sandbox images.
pub fn render_declarative(params: &TemplateParams) -> Result<Rendered, ParamError> {
    let base_pkgs = |extra: &[&str]| -> Vec<String> {
        let mut v: Vec<String> = ["ca-certificates-bundle", "tzdata", "wolfi-baselayout"].iter().chain(extra.iter()).map(|s| s.to_string()).collect();
        v.sort();
        v
    };
    match params {
        TemplateParams::Go(p) => {
            check_go(p)?;
            let id = TemplateId::Go;
            let desc = format!("Go {} app on Wolfi", p.go);
            let pipeline = vec![
                "export CGO_ENABLED=0 GOTOOLCHAIN=local GOFLAGS=-trimpath".to_string(),
                format!("go build -ldflags=\"-s -w\" -o \"${{{{targets.destdir}}}}/usr/bin/{}\" {}", p.bin, p.main_package),
            ];
            let mel = melange(&p.meta, id, &desc, vec!["busybox".into(), "ca-certificates-bundle".into(), "git".into(), format!("go-{}", p.go)], &pipeline, true, "Go modules are downloaded during the build: allow network for melange, or run `go mod vendor` first.")?;
            let mut pk = base_pkgs(&[]);
            pk.push(format!("{}@local", p.meta.name));
            let ep = std::iter::once(format!("/usr/bin/{}", p.bin)).chain(p.args.iter().cloned()).collect::<Vec<_>>().join(" ");
            let ap = apko(Apko { meta: &p.meta, id, desc, hint: app_hint(&p.meta.name), local: true, packages: pk, paths: data_paths(&p.data_dir), work_dir: None, env: env_pairs(p.port, &p.env), entrypoint: Some(ep) })?;
            Ok(Rendered { template: id, files: vec![mel, ap], images: vec![], notes: vec![] })
        }
        TemplateParams::Rust(p) => {
            check_binary(&p.binary())?;
            check("rust", RUST_VERSION.is_match(&p.rust), "a version like 1.100")?;
            let id = TemplateId::Rust;
            let desc = format!("Rust {} app on Wolfi", p.rust);
            let pkg_flag = p.package.as_ref().map(|pk| format!(" --package {pk}")).unwrap_or_default();
            let pipeline = vec![
                "if [ -f Cargo.lock ]; then locked=--locked; else locked=; fi".to_string(),
                format!("cargo build --release $locked{pkg_flag} --bin {}", p.bin),
                format!("install -Dm755 \"target/release/{}\" \"${{{{targets.destdir}}}}/usr/bin/{}\"", p.bin, p.bin),
            ];
            let mel = melange(&p.meta, id, &desc, vec!["build-base".into(), "busybox".into(), "ca-certificates-bundle".into(), format!("rust-{}", p.rust)], &pipeline, true, "Crates are downloaded during the build: allow network for melange, or run `cargo vendor` first.")?;
            let mut pk = base_pkgs(&[]);
            pk.push(format!("{}@local", p.meta.name));
            let ep = std::iter::once(format!("/usr/bin/{}", p.bin)).chain(p.args.iter().cloned()).collect::<Vec<_>>().join(" ");
            let ap = apko(Apko { meta: &p.meta, id, desc, hint: app_hint(&p.meta.name), local: true, packages: pk, paths: data_paths(&p.data_dir), work_dir: None, env: env_pairs(p.port, &p.env), entrypoint: Some(ep) })?;
            Ok(Rendered { template: id, files: vec![mel, ap], images: vec![], notes: vec![] })
        }
        TemplateParams::StaticSite(p) => {
            check_static(p)?;
            let id = TemplateId::StaticSite;
            let desc = "Static site served by Caddy on Wolfi".to_string();
            let mut pipeline = Vec::new();
            let mut build_pkgs = vec!["busybox".to_string()];
            let src = match &p.build {
                Some(b) => {
                    let ni = node_install(b.package_manager, "", false, None, &[]);
                    build_pkgs.extend(node_packages(b.node_major, b.package_manager));
                    pipeline.push(ni.install);
                    pipeline.push(format!("{} run {}", if b.package_manager == NodePackageManager::Pnpm { "pnpm" } else { "npm" }, b.script));
                    b.output.clone()
                }
                None => p.site_dir.clone(),
            };
            pipeline.push("mkdir -p \"${{targets.destdir}}/srv\" \"${{targets.destdir}}/etc/caddy\"".into());
            pipeline.push(format!("cp -r {src}/. \"${{{{targets.destdir}}}}/srv/\""));
            pipeline.push("rm -rf \"${{targets.destdir}}/srv/Caddyfile\" \"${{targets.destdir}}/srv/melange.yaml\" \"${{targets.destdir}}/srv/apko.yaml\" \"${{targets.destdir}}/srv/packages\" \"${{targets.destdir}}/srv/node_modules\"".into());
            pipeline.push("install -m644 Caddyfile \"${{targets.destdir}}/etc/caddy/Caddyfile\"".into());
            let note = if p.build.is_some() { "npm packages are downloaded during the build: allow network for melange." } else { "" };
            let mel = melange(&p.meta, id, &desc, build_pkgs, &pipeline, false, note)?;
            let mut pk = base_pkgs(&["caddy"]);
            pk.push(format!("{}@local", p.meta.name));
            let ap = apko(Apko {
                meta: &p.meta,
                id,
                desc,
                hint: app_hint(&p.meta.name),
                local: true,
                packages: pk,
                paths: vec![],
                work_dir: Some("/srv".into()),
                env: vec![("XDG_CONFIG_HOME".into(), "/tmp/caddy".into()), ("XDG_DATA_HOME".into(), "/tmp/caddy".into())],
                entrypoint: Some("/usr/bin/caddy run --config /etc/caddy/Caddyfile --adapter caddyfile".into()),
            })?;
            let caddy = RenderedFile { path: "Caddyfile".into(), text: caddyfile(p)? };
            Ok(Rendered { template: id, files: vec![mel, ap, caddy], images: vec![], notes: vec![] })
        }
        TemplateParams::Sandbox(p) => {
            let (mut pkgs, caches) = sandbox_parts(p)?;
            pkgs.extend(["busybox".to_string(), "ca-certificates-bundle".into(), "wolfi-baselayout".into()]);
            pkgs.sort();
            pkgs.dedup();
            let id = TemplateId::for_sandbox(p.stack);
            let stack = p.stack.as_str();
            let meta = Meta { name: format!("mn-sandbox-{stack}"), ..Meta::default() };
            let mut dirs = vec!["/work"];
            dirs.extend(caches.iter().copied());
            let ap = apko(Apko {
                meta: &meta,
                id,
                desc: format!("Maker's Notebook sandbox: {stack} toolchain on Wolfi"),
                hint: vec![format!("apko build apko.yaml mn-sandbox-{stack}:apko sandbox.tar --arch x86_64"), "docker load < sandbox.tar".into()],
                local: false,
                packages: pkgs,
                paths: dirs,
                work_dir: Some("/work".into()),
                env: vec![],
                entrypoint: None,
            })?;
            Ok(Rendered { template: id, files: vec![ap], images: vec![], notes: vec![] })
        }
        other => Err(ParamError::NoDeclarative(other.id().as_str().to_string())),
    }
}

fn data_paths(d: &Option<String>) -> Vec<&str> {
    d.as_deref().map(|d| vec![d]).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(quote(r#"a "b" $c \d"#), r#""a \"b\" \$c \\d""#);
        assert_eq!(instr("ENV", &[("A".into(), "1".into()), ("B".into(), "2".into())]), "ENV A=\"1\" \\\n    B=\"2\"");
    }

    #[test]
    fn ids_round_trip() {
        for id in TemplateId::all() {
            assert_eq!(TemplateId::parse(id.as_str()), Some(*id));
            assert_eq!(TemplateParams::defaults(*id).id(), *id);
        }
    }
}
