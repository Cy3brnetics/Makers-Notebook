//! Which stack a project is, from its files: the project root and its
//! immediate subfolders (the UI builder writes pairs as `web/` + `server/`).
//! Each finding suggests template params and a sandbox profile; PlatformIO
//! firmware gets advice instead (the host toolchain is the better place).

use crate::sandbox::SandboxStack;
use crate::templates::{
    BunParams, DenoParams, GoParams, Meta, NodePackageManager, NodeParams, PythonDeps, PythonEntry, PythonInstaller, PythonParams, RustParams, SiteBuild, StaticSiteParams, TemplateParams, DEFAULT_NODE,
};
use serde::Serialize;
use serde_json::Value;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum StackKind {
    Node,
    Python,
    Rust,
    Go,
    Deno,
    Bun,
    StaticSite,
    #[serde(rename = "platformio")]
    PlatformIO,
    Tauri,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DetectedStack {
    pub kind: StackKind,
    /// Folder relative to the project root ("" for the root).
    pub dir: String,
    /// The files that gave it away.
    pub evidence: Vec<String>,
    /// npm, pnpm, yarn, bun; pip, uv, poetry, pipenv.
    pub package_manager: Option<String>,
    /// Package or crate name.
    pub name: Option<String>,
    pub entry: Option<String>,
    pub port: Option<u16>,
    /// Template params to start from (None when no template fits).
    pub suggested: Option<TemplateParams>,
    /// Sandbox profile for running its tests and scripts.
    pub sandbox: Option<SandboxStack>,
    pub advice: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Detection {
    /// Root findings first, then subfolders in name order.
    pub stacks: Vec<DetectedStack>,
}

impl Detection {
    pub fn primary(&self) -> Option<&DetectedStack> {
        self.stacks.first()
    }

    /// The sandbox to use for the project: the primary stack's, else base.
    pub fn sandbox_stack(&self) -> SandboxStack {
        self.stacks.iter().find_map(|s| s.sandbox).unwrap_or(SandboxStack::Base)
    }
}

const PLATFORMIO_ADVICE: &str = "PlatformIO/ESP firmware: host toolchain recommended. A Wolfi Python image can `pip install platformio`, but PlatformIO downloads each platform's toolchain on first build (network), the toolchains are large, and uploading or monitoring needs the USB serial device, which the sandbox never passes through. Build and flash with the app's PlatformIO integration on the host.";
const TAURI_ADVICE: &str = "Tauri desktop app: the web part can run as a static site (the suggestion builds it with Node and serves dist/), but calls to Tauri commands only work in the desktop shell, which a container cannot run.";

const SKIP_SUBDIRS: &[&str] = &["node_modules", ".git", "target", ".venv", "venv", "__pycache__", "dist", "build", ".maker", ".pio", "vendor", ".next", ".svelte-kit", "src-tauri", "coverage", ".cache"];

pub fn detect(root: &Path) -> Detection {
    let mut stacks = detect_dir(root, "");
    let mut subdirs: Vec<String> = std::fs::read_dir(root)
        .map(|rd| rd.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| !n.starts_with('.') && !SKIP_SUBDIRS.contains(&n.as_str())).collect())
        .unwrap_or_default();
    subdirs.sort();
    for d in subdirs {
        stacks.extend(detect_dir(root, &d));
    }
    Detection { stacks }
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out: String = out.trim_matches(|c: char| !c.is_ascii_alphanumeric()).chars().take(63).collect();
    let out = out.trim_end_matches(|c: char| !c.is_ascii_alphanumeric()).to_string();
    if out.is_empty() {
        "app".into()
    } else {
        out
    }
}

fn meta(name: &str) -> Meta {
    Meta { name: slug(name), ..Meta::default() }
}

fn read(dir: &Path, f: &str) -> Option<String> {
    std::fs::read_to_string(dir.join(f)).ok()
}

fn stack(kind: StackKind, dir: &str) -> DetectedStack {
    DetectedStack { kind, dir: dir.to_string(), evidence: vec![], package_manager: None, name: None, entry: None, port: None, suggested: None, sandbox: None, advice: None }
}

fn detect_dir(root: &Path, rel: &str) -> Vec<DetectedStack> {
    let dir = if rel.is_empty() { root.to_path_buf() } else { root.join(rel) };
    let has = |f: &str| dir.join(f).is_file();
    let dir_name = if rel.is_empty() { root.canonicalize().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string())).unwrap_or_else(|| "app".into()) } else { rel.to_string() };
    let mut out = Vec::new();

    if has("platformio.ini") {
        let mut s = stack(StackKind::PlatformIO, rel);
        s.evidence.push("platformio.ini".into());
        s.advice = Some(PLATFORMIO_ADVICE.into());
        out.push(s);
    }
    let tauri = dir.join("src-tauri/tauri.conf.json").is_file();
    if tauri {
        let mut s = stack(StackKind::Tauri, rel);
        s.evidence.push("src-tauri/tauri.conf.json".into());
        s.advice = Some(TAURI_ADVICE.into());
        s.sandbox = Some(SandboxStack::Node);
        s.suggested = Some(TemplateParams::StaticSite(StaticSiteParams { meta: meta(&dir_name), build: Some(SiteBuild { node_major: DEFAULT_NODE, package_manager: node_pm(&dir).0, script: "build".into(), output: "dist".into() }), spa: true, ..StaticSiteParams::default() }));
        out.push(s);
    }
    if has("Cargo.toml") {
        out.push(rust(&dir, rel));
    }
    if has("go.mod") {
        out.push(go(&dir, rel));
    }
    if has("pyproject.toml") || has("requirements.txt") || has("setup.py") || has("Pipfile") {
        out.push(python(&dir, rel, &dir_name));
    }
    if has("deno.json") || has("deno.jsonc") {
        out.push(deno(&dir, rel, &dir_name));
    }
    if has("package.json") && !tauri {
        out.push(node_like(&dir, rel, &dir_name));
    } else if has("index.html") && !has("package.json") {
        let mut s = stack(StackKind::StaticSite, rel);
        s.evidence.push("index.html".into());
        s.suggested = Some(TemplateParams::StaticSite(StaticSiteParams { meta: meta(&dir_name), ..StaticSiteParams::default() }));
        s.sandbox = Some(SandboxStack::Base);
        out.push(s);
    }
    out
}

fn rust(dir: &Path, rel: &str) -> DetectedStack {
    let mut s = stack(StackKind::Rust, rel);
    s.evidence.push("Cargo.toml".into());
    if dir.join("Cargo.lock").is_file() {
        s.evidence.push("Cargo.lock".into());
    }
    s.package_manager = Some("cargo".into());
    s.sandbox = Some(SandboxStack::Rust);
    let parsed: Option<toml::Value> = read(dir, "Cargo.toml").and_then(|t| t.parse::<toml::Value>().ok());
    let name = parsed.as_ref().and_then(|v| v.get("package")).and_then(|p| p.get("name")).and_then(|n| n.as_str()).map(str::to_string);
    let bins: Vec<String> = parsed.as_ref().and_then(|v| v.get("bin")).and_then(|b| b.as_array()).map(|a| a.iter().filter_map(|b| b.get("name").and_then(|n| n.as_str()).map(str::to_string)).collect()).unwrap_or_default();
    s.name = name.clone();
    match (&name, bins.first()) {
        (Some(n), first) => {
            let bin = first.cloned().unwrap_or_else(|| n.clone());
            s.entry = Some(bin.clone());
            s.suggested = Some(TemplateParams::Rust(RustParams { meta: meta(n), bin, ..RustParams::default() }));
        }
        (None, _) if parsed.as_ref().is_some_and(|v| v.get("workspace").is_some()) => {
            s.advice = Some("Cargo workspace: pick the package and binary for the image (the rust template's package and bin).".into());
        }
        _ => {}
    }
    s
}

fn go(dir: &Path, rel: &str) -> DetectedStack {
    let mut s = stack(StackKind::Go, rel);
    s.evidence.push("go.mod".into());
    s.package_manager = Some("go".into());
    s.sandbox = Some(SandboxStack::Go);
    let module = read(dir, "go.mod").and_then(|t| t.lines().find_map(|l| l.trim().strip_prefix("module ").map(|m| m.trim().trim_matches('"').to_string())));
    s.name = module.clone();
    let main = if dir.join("main.go").is_file() {
        Some(".".to_string())
    } else {
        let mut cmds: Vec<String> = std::fs::read_dir(dir.join("cmd")).map(|rd| rd.flatten().filter(|e| e.path().join("main.go").is_file()).map(|e| e.file_name().to_string_lossy().to_string()).collect()).unwrap_or_default();
        cmds.sort();
        cmds.first().map(|c| format!("./cmd/{c}"))
    };
    if let Some(main) = main {
        let last_mod = module.as_deref().and_then(|m| m.rsplit('/').next()).unwrap_or("app");
        let bin = if main == "." { slug(last_mod) } else { slug(main.rsplit('/').next().unwrap_or("app")) };
        s.entry = Some(main.clone());
        s.suggested = Some(TemplateParams::Go(GoParams { meta: meta(last_mod), main_package: main, bin, ..GoParams::default() }));
    }
    s
}

fn python(dir: &Path, rel: &str, dir_name: &str) -> DetectedStack {
    let mut s = stack(StackKind::Python, rel);
    s.sandbox = Some(SandboxStack::Python);
    for f in ["pyproject.toml", "requirements.txt", "setup.py", "Pipfile", "uv.lock", "poetry.lock", "Pipfile.lock"] {
        if dir.join(f).is_file() {
            s.evidence.push(f.into());
        }
    }
    let has = |f: &str| dir.join(f).is_file();
    s.package_manager = Some(
        if has("uv.lock") {
            "uv"
        } else if has("poetry.lock") {
            "poetry"
        } else if has("Pipfile.lock") || has("Pipfile") {
            "pipenv"
        } else {
            "pip"
        }
        .into(),
    );
    let text = format!("{}\n{}", read(dir, "requirements.txt").unwrap_or_default(), read(dir, "pyproject.toml").unwrap_or_default()).to_ascii_lowercase();
    let mentions = |pkg: &str| text.lines().any(|l| {
        let l = l.trim().trim_start_matches(['"', '\'']);
        l.starts_with(pkg) && l[pkg.len()..].chars().next().is_none_or(|c| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
    });
    let name = read(dir, "pyproject.toml").and_then(|t| t.parse::<toml::Value>().ok()).and_then(|v| v.get("project").and_then(|p| p.get("name")).and_then(|n| n.as_str()).map(str::to_string));
    s.name = name.clone();
    let module = ["app.py", "main.py", "server.py"].iter().find(|f| has(f)).map(|f| f.trim_end_matches(".py").to_string());
    let deps = if has("requirements.txt") && !has("uv.lock") { PythonDeps::Requirements { file: "requirements.txt".into() } } else if has("pyproject.toml") { PythonDeps::Project } else { PythonDeps::Requirements { file: "requirements.txt".into() } };
    let (entry, port) = if mentions("fastapi") || mentions("uvicorn") || mentions("starlette") {
        let m = module.clone().unwrap_or_else(|| "app".into());
        (PythonEntry::Command { program: "uvicorn".into(), args: vec![format!("{m}:app"), "--host".into(), "0.0.0.0".into(), "--port".into(), "8000".into()] }, Some(8000))
    } else if mentions("gunicorn") {
        let m = module.clone().unwrap_or_else(|| "app".into());
        (PythonEntry::Command { program: "gunicorn".into(), args: vec!["--bind".into(), "0.0.0.0:8000".into(), format!("{m}:app")] }, Some(8000))
    } else if mentions("flask") {
        let m = module.clone().unwrap_or_else(|| "app".into());
        (PythonEntry::Command { program: "flask".into(), args: vec!["--app".into(), m, "run".into(), "--host".into(), "0.0.0.0".into(), "--port".into(), "8000".into()] }, Some(8000))
    } else if let Some(m) = &module {
        (PythonEntry::Script { path: format!("{m}.py"), args: vec![] }, None)
    } else {
        (PythonEntry::Module { module: name.clone().unwrap_or_else(|| "app".into()).replace('-', "_"), args: vec![] }, None)
    };
    s.port = port;
    s.entry = Some(match &entry {
        PythonEntry::Command { program, args } => format!("{program} {}", args.join(" ")),
        PythonEntry::Script { path, .. } => path.clone(),
        PythonEntry::Module { module, .. } => format!("-m {module}"),
    });
    let installer = PythonInstaller::Uv;
    s.suggested = Some(TemplateParams::Python(PythonParams { meta: meta(name.as_deref().unwrap_or(dir_name)), installer, deps, entry, port, health_path: port.map(|_| "/".into()), ..PythonParams::default() }));
    s
}

fn deno(dir: &Path, rel: &str, dir_name: &str) -> DetectedStack {
    let mut s = stack(StackKind::Deno, rel);
    s.evidence.push(if dir.join("deno.json").is_file() { "deno.json".into() } else { "deno.jsonc".into() });
    s.package_manager = Some("deno".into());
    let entry = ["main.ts", "mod.ts", "server.ts", "src/main.ts", "main.js"].iter().find(|f| dir.join(f).is_file()).map(|f| f.to_string());
    s.entry = entry.clone();
    s.suggested = Some(TemplateParams::Deno(DenoParams { meta: meta(dir_name), entry: entry.unwrap_or_else(|| "main.ts".into()), ..DenoParams::default() }));
    s
}

fn node_pm(dir: &Path) -> (NodePackageManager, &'static str, Option<&'static str>) {
    let has = |f: &str| dir.join(f).is_file();
    if has("pnpm-lock.yaml") {
        (NodePackageManager::Pnpm, "pnpm", Some("pnpm-lock.yaml"))
    } else if has("yarn.lock") {
        (NodePackageManager::Npm, "yarn", Some("yarn.lock"))
    } else if has("package-lock.json") {
        (NodePackageManager::Npm, "npm", Some("package-lock.json"))
    } else {
        let field = read(dir, "package.json").and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v.get("packageManager").and_then(|p| p.as_str()).map(str::to_string)).unwrap_or_default();
        if field.starts_with("pnpm") {
            (NodePackageManager::Pnpm, "pnpm", None)
        } else {
            (NodePackageManager::Npm, "npm", None)
        }
    }
}

const SERVER_DEPS: &[&str] = &["express", "fastify", "koa", "hono", "@hono/node-server", "@nestjs/core", "restify", "@hapi/hapi", "socket.io", "ws", "polka", "h3", "elysia"];
const FRONTEND_DEPS: &[&str] = &["vite", "@sveltejs/kit", "astro", "react-scripts", "@angular/core", "parcel", "@vue/cli-service", "@11ty/eleventy"];
const NATIVE_DEPS: &[&str] = &["better-sqlite3", "sqlite3", "bcrypt", "argon2", "canvas", "node-pty", "re2", "serialport", "@serialport/bindings-cpp", "zeromq", "usb", "cpu-features"];

fn node_like(dir: &Path, rel: &str, dir_name: &str) -> DetectedStack {
    let has = |f: &str| dir.join(f).is_file();
    let bun = has("bun.lock") || has("bun.lockb") || has("bunfig.toml");
    let json: Option<Value> = read(dir, "package.json").and_then(|t| serde_json::from_str(&t).ok());
    let (pm, pm_name, lock) = node_pm(dir);
    let mut s = stack(if bun { StackKind::Bun } else { StackKind::Node }, rel);
    s.evidence.push("package.json".into());
    if bun {
        s.evidence.push(if has("bun.lock") { "bun.lock".into() } else if has("bun.lockb") { "bun.lockb".into() } else { "bunfig.toml".into() });
        s.package_manager = Some("bun".into());
    } else {
        if let Some(l) = lock {
            s.evidence.push(l.into());
        }
        s.package_manager = Some(pm_name.into());
    }
    let Some(json) = json else {
        s.advice = Some("package.json could not be read as JSON".into());
        s.sandbox = Some(SandboxStack::Node);
        return s;
    };
    let name = json.get("name").and_then(|n| n.as_str()).map(str::to_string);
    s.name = name.clone();
    let deps: Vec<String> = ["dependencies", "devDependencies"].iter().filter_map(|k| json.get(k).and_then(|d| d.as_object())).flat_map(|o| o.keys().cloned()).collect();
    let dep = |d: &str| deps.iter().any(|x| x == d);
    let scripts = json.get("scripts").and_then(|s| s.as_object());
    let script = |k: &str| scripts.and_then(|s| s.get(k)).and_then(|v| v.as_str()).map(str::to_string);
    let entry_from_start = script("start").and_then(|st| {
        let w: Vec<&str> = st.split_whitespace().collect();
        let i = w.iter().position(|x| *x == "node" || *x == "bun")?;
        w.get(i + 1).filter(|f| !f.starts_with('-')).map(|f| f.to_string())
    });
    let entry = entry_from_start.or_else(|| json.get("main").and_then(|m| m.as_str()).map(str::to_string)).or_else(|| json.get("module").and_then(|m| m.as_str()).map(str::to_string));
    let meta = meta(name.as_deref().unwrap_or(dir_name));
    s.sandbox = Some(SandboxStack::Node);
    if bun {
        let e = entry.clone().unwrap_or_else(|| "index.ts".into());
        s.entry = Some(e.clone());
        s.port = Some(3000);
        s.suggested = Some(TemplateParams::Bun(BunParams { meta, entry: e, build_script: script("build").map(|_| "build".into()), ..BunParams::default() }));
        return s;
    }
    let server = SERVER_DEPS.iter().any(|d| dep(d));
    let frontend = FRONTEND_DEPS.iter().any(|d| dep(d));
    if !server && (frontend || script("build").is_some_and(|b| b.contains("vite") || b.contains("astro") || b.contains("react-scripts"))) {
        s.kind = StackKind::StaticSite;
        let output = if dep("@sveltejs/kit") || dep("react-scripts") { "build" } else { "dist" };
        let spa = !dep("astro") && !dep("@11ty/eleventy");
        s.suggested = Some(TemplateParams::StaticSite(StaticSiteParams { meta, build: Some(SiteBuild { node_major: DEFAULT_NODE, package_manager: pm, script: "build".into(), output: output.into() }), spa, ..StaticSiteParams::default() }));
        return s;
    }
    let e = entry.unwrap_or_else(|| "index.js".into());
    s.entry = Some(e.clone());
    s.port = Some(3000);
    let native: Vec<String> = NATIVE_DEPS.iter().filter(|d| dep(d)).map(|d| d.to_string()).collect();
    s.suggested = Some(TemplateParams::Node(NodeParams {
        meta,
        package_manager: pm,
        entry: vec![e],
        build_script: script("build").map(|_| "build".into()),
        native_addons: !native.is_empty(),
        allow_scripts: native,
        ..NodeParams::default()
    }));
    if pm_name == "yarn" {
        s.advice = Some("yarn project: the node template installs with npm (or switch it to pnpm); check that package-lock.json or the yarn.lock resolution matches.".into());
    }
    s
}
