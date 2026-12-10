//! Container files for projects the UI builder (`mn-uibuilder`) generates:
//! its backends (Express, FastAPI, Axum), static targets, the Tauri app's web
//! part, and frontend + backend pairs. The generator calls
//! [`container_files`] and adds the files to its plan like any other
//! generated file; nothing here reads or writes the project.
//!
//! Layouts it knows (from `mn-uibuilder/src/gen`):
//! - backend only: `server.js` + package.json (Express, port 3001, `DB_PATH`),
//!   `app.py` + requirements.txt (FastAPI, port 8000, SQLite next to app.py),
//!   `src/main.rs` + Cargo.toml (Axum, port 3002, `DB_PATH`);
//! - a pair: the frontend in `web/`, the backend in `server/`; Express serves
//!   `../web/dist`, the others serve only `/api`.

use crate::templates::{render, ApiProxy, FrontendBuild, Meta, NodePackageManager, NodeParams, Pins, PythonDeps, PythonEntry, PythonInstaller, PythonParams, RustLinkage, RustParams, SiteBuild, StaticSiteParams, TemplateParams, DEFAULT_NODE};
use crate::util::safe_rel_path;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiContainerRequest {
    /// The UI builder target (`react`, `website-static`, `node-express`, …).
    pub target: String,
    /// The paired backend, if any (`node-express`, `python-fastapi`, `rust-axum`).
    pub backend: Option<String>,
    /// The generated project's folder, relative to the project root.
    pub out_dir: String,
    /// Image name (made lowercase and safe).
    pub name: String,
    /// The Axum server's crate/binary name (`<slug>-server` in the generator).
    pub rust_bin: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ContainerFile {
    /// Relative to the project root (inside `out_dir`).
    pub path: String,
    pub text: String,
}

const EXPRESS_PORT: u16 = 3001;
const FASTAPI_PORT: u16 = 8000;
const AXUM_PORT: u16 = 3002;
const WEB_PORT: u16 = 8080;
const HOST_NOTE: &str = "HOST=0.0.0.0: inside a container the server must listen on all interfaces; the generated server has to read HOST for -p to reach it.";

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
    let out = out.trim_matches(|c: char| !c.is_ascii_alphanumeric()).chars().take(56).collect::<String>();
    if out.is_empty() {
        "app".into()
    } else {
        out
    }
}

fn meta(name: &str, note: Option<&str>) -> Meta {
    Meta { name: name.to_string(), note: note.map(str::to_string), ..Meta::default() }
}

fn backend_params(backend: &str, name: &str, rust_bin: Option<&str>) -> Result<(TemplateParams, u16), String> {
    let data_env = |extra: &[(&str, &str)]| extra.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<BTreeMap<_, _>>();
    Ok(match backend {
        "node-express" => (
            TemplateParams::Node(NodeParams {
                meta: meta(name, Some(HOST_NOTE)),
                node_major: DEFAULT_NODE,
                entry: vec!["server.js".into()],
                native_addons: true,
                allow_scripts: vec!["better-sqlite3".into()],
                port: Some(EXPRESS_PORT),
                health_path: Some("/".into()),
                env: data_env(&[("DB_PATH", "/data/app.db"), ("HOST", "0.0.0.0")]),
                data_dir: Some("/data".into()),
                ..NodeParams::default()
            }),
            EXPRESS_PORT,
        ),
        "python-fastapi" => (
            TemplateParams::Python(PythonParams {
                meta: meta(name, Some("uvicorn serves app:app on 0.0.0.0 directly; app.db is a link into the /data volume, so the code stays read-only.")),
                installer: PythonInstaller::Uv,
                deps: PythonDeps::Requirements { file: "requirements.txt".into() },
                entry: PythonEntry::Command { program: "uvicorn".into(), args: vec!["app:app".into(), "--host".into(), "0.0.0.0".into(), "--port".into(), FASTAPI_PORT.to_string()] },
                port: Some(FASTAPI_PORT),
                health_path: Some("/api/state".into()),
                data_dir: Some("/data".into()),
                data_links: vec!["app.db".into()],
                ..PythonParams::default()
            }),
            FASTAPI_PORT,
        ),
        "rust-axum" => {
            let bin = rust_bin.filter(|b| !b.is_empty()).ok_or("rust-axum needs rust_bin (the generated server crate's name)")?;
            (
                TemplateParams::Rust(RustParams {
                    meta: meta(name, Some(HOST_NOTE)),
                    linkage: RustLinkage::Static,
                    bin: bin.to_string(),
                    port: Some(AXUM_PORT),
                    env: data_env(&[("DB_PATH", "/data/app.db"), ("HOST", "0.0.0.0")]),
                    data_dir: Some("/data".into()),
                    // The server seeds an empty database from ./seed.json.
                    assets: vec!["seed.json".into()],
                    ..RustParams::default()
                }),
                AXUM_PORT,
            )
        }
        other => return Err(format!("unknown backend {other}; backends: node-express, python-fastapi, rust-axum")),
    })
}

/// (build output folder, single-page app?) for frontends that build with Node.
fn frontend_build(target: &str) -> Option<(&'static str, bool)> {
    match target {
        "react" | "vue" | "svelte" => Some(("dist", true)),
        "sveltekit" => Some(("build", true)),
        _ => None,
    }
}

fn static_params(target: &str, name: &str, api_port: Option<u16>) -> Result<StaticSiteParams, String> {
    let mut p = StaticSiteParams { meta: meta(name, None), port: WEB_PORT, ..StaticSiteParams::default() };
    match target {
        "website-static" => {}
        "html" => p.spa = true,
        "tauri-app" => {
            p.meta.note = Some("Web part of a Tauri app: the collections go through Tauri commands, which only the desktop shell has; this image serves the built frontend only.".into());
            p.build = Some(SiteBuild { node_major: DEFAULT_NODE, package_manager: NodePackageManager::Npm, script: "build".into(), output: "dist".into() });
            p.spa = true;
        }
        t => match frontend_build(t) {
            Some((out, spa)) => {
                p.build = Some(SiteBuild { node_major: DEFAULT_NODE, package_manager: NodePackageManager::Npm, script: "build".into(), output: out.into() });
                p.spa = spa;
            }
            None => return Err(format!("{t} has no container image (device targets build firmware on the host)")),
        },
    }
    if let Some(port) = api_port {
        p.api_proxy = Some(ApiProxy { path: "/api".into(), upstream: format!("api:{port}") });
    }
    Ok(p)
}

fn emit(out: &mut Vec<ContainerFile>, dir: &str, params: &TemplateParams) -> Result<(), String> {
    let r = render(params, &Pins::new()).map_err(|e| e.to_string())?;
    for f in r.files {
        out.push(ContainerFile { path: format!("{dir}/{}", f.path), text: f.text });
    }
    Ok(())
}

struct Service<'a> {
    name: &'a str,
    build: &'a str,
    image: String,
    ports: Option<u16>,
    data: bool,
    depends_on: Option<&'a str>,
}

fn compose(services: &[Service]) -> String {
    let mut s = String::from("# Runs the generated project hardened: docker compose up --build\n# Generated by Maker's Notebook. Read-only root filesystem, no capabilities,\n# no privilege escalation, nonroot (65532). Pin the base images in each\n# Dockerfile (Containers > Pin) before you ship.\nservices:\n");
    let mut volumes = Vec::new();
    for sv in services {
        s.push_str(&format!("  {}:\n    build: {}\n    image: {}\n", sv.name, sv.build, sv.image));
        if let Some(p) = sv.ports {
            s.push_str(&format!("    ports:\n      - \"{p}:{p}\"\n"));
        }
        s.push_str("    read_only: true\n    tmpfs:\n      - /tmp\n    cap_drop:\n      - ALL\n    security_opt:\n      - no-new-privileges:true\n    user: \"65532:65532\"\n");
        if sv.data {
            let v = format!("{}-data", sv.name);
            s.push_str(&format!("    volumes:\n      - {v}:/data\n"));
            volumes.push(v);
        }
        if let Some(d) = sv.depends_on {
            s.push_str(&format!("    depends_on:\n      - {d}\n"));
        }
        s.push_str("    restart: unless-stopped\n");
    }
    if !volumes.is_empty() {
        s.push_str("volumes:\n");
        for v in volumes {
            s.push_str(&format!("  {v}:\n"));
        }
    }
    s
}

/// The container files (Dockerfile(s), .dockerignore, Caddyfile, compose.yaml)
/// for a generated UI builder project, sorted by path.
pub fn container_files(req: &UiContainerRequest) -> Result<Vec<ContainerFile>, String> {
    let out = req.out_dir.trim_end_matches('/');
    if !safe_rel_path(out, false) {
        return Err("out_dir must be a folder inside the project".into());
    }
    let name = slug(&req.name);
    let backend = req.backend.as_deref().filter(|b| !b.is_empty());
    let mut files = Vec::new();
    match backend {
        None => match req.target.as_str() {
            b @ ("node-express" | "python-fastapi" | "rust-axum") => {
                let (params, port) = backend_params(b, &name, req.rust_bin.as_deref())?;
                emit(&mut files, out, &params)?;
                files.push(ContainerFile { path: format!("{out}/compose.yaml"), text: compose(&[Service { name: "app", build: ".", image: name.clone(), ports: Some(port), data: true, depends_on: None }]) });
            }
            t => {
                let params = static_params(t, &name, None)?;
                emit(&mut files, out, &TemplateParams::StaticSite(params))?;
                files.push(ContainerFile { path: format!("{out}/compose.yaml"), text: compose(&[Service { name: "web", build: ".", image: name.clone(), ports: Some(WEB_PORT), data: false, depends_on: None }]) });
            }
        },
        Some(b) => {
            if !matches!(req.target.as_str(), "html" | "react" | "vue" | "svelte" | "sveltekit") {
                return Err(format!("{} does not pair with a backend", req.target));
            }
            let (mut params, port) = backend_params(b, &name, req.rust_bin.as_deref())?;
            let single = b == "node-express" && matches!(req.target.as_str(), "react" | "vue" | "svelte");
            if single {
                // Express serves ../web/dist: build the frontend in its own stage and copy it there.
                if let TemplateParams::Node(n) = &mut params {
                    n.app_dir = Some("server".into());
                    n.frontend = Some(FrontendBuild { dir: "web".into(), script: "build".into(), output: "dist".into(), package_manager: NodePackageManager::Npm });
                }
                emit(&mut files, out, &params)?;
                files.push(ContainerFile { path: format!("{out}/compose.yaml"), text: compose(&[Service { name: "app", build: ".", image: name.clone(), ports: Some(port), data: true, depends_on: None }]) });
            } else {
                emit(&mut files, &format!("{out}/server"), &params)?;
                let web = static_params(&req.target, &format!("{name}-web"), Some(port))?;
                emit(&mut files, &format!("{out}/web"), &TemplateParams::StaticSite(web))?;
                files.push(ContainerFile {
                    path: format!("{out}/compose.yaml"),
                    text: compose(&[
                        Service { name: "api", build: "./server", image: format!("{name}-api"), ports: None, data: true, depends_on: None },
                        Service { name: "web", build: "./web", image: format!("{name}-web"), ports: Some(WEB_PORT), data: false, depends_on: Some("api") },
                    ]),
                });
            }
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}
