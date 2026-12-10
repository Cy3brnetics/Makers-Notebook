//! Compose stacks: detected from `com.docker.compose.*` labels; operated
//! with `docker compose -p <project> [--project-directory <dir>] -f <file>… <verb>`
//! (the local CLI with a fixed argv and no shell, or the same argv over SSH
//! exec); compose files read/written (backups go to the app data folder,
//! never next to the stack); new stacks from mn-containers' Wolfi templates.

use crate::error::{Result, SquirrelError};
use crate::model::ContainerRow;
use crate::ssh::SshLink;
use crate::validate;
use mn_containers::templates::{self, Pins, TemplateId, TemplateKind, TemplateParams};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};

/// Where a docker/podman CLI runs.
#[derive(Clone)]
pub enum Cli {
    Local { program: PathBuf },
    Remote { link: Arc<SshLink>, program: String },
}

#[derive(Debug, Clone, Serialize)]
pub struct CliResult {
    pub code: Option<i32>,
    pub ok: bool,
    /// Last stderr lines (for messages).
    pub stderr_tail: String,
}

impl Cli {
    /// Run `program args…`; `on_line(is_stderr, line)` per output line.
    pub async fn run(&self, args: &[String], timeout: Duration, on_line: impl Fn(bool, &str) + Send + Sync + 'static) -> Result<CliResult> {
        let on_line = Arc::new(on_line);
        let tail = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let t2 = tail.clone();
        let cb = move |err: bool, l: &str| {
            if err {
                let mut t = t2.lock().unwrap();
                t.push(l.to_string());
                if t.len() > 20 {
                    t.remove(0);
                }
            }
            on_line(err, l);
        };
        let code = match self {
            Cli::Remote { link, program } => {
                let mut argv = vec![program.clone()];
                argv.extend(args.iter().cloned());
                link.exec_lines(&argv, timeout, cb).await?.code.map(|c| c as i32)
            }
            Cli::Local { program } => {
                let mut child = tokio::process::Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true).spawn().map_err(|e| SquirrelError::Other(format!("cannot run {}: {e}", program.display())))?;
                let out = child.stdout.take().expect("piped");
                let err = child.stderr.take().expect("piped");
                let cb = Arc::new(cb);
                let (c1, c2) = (cb.clone(), cb.clone());
                let r1 = tokio::spawn(async move {
                    let mut l = BufReader::new(out).lines();
                    while let Ok(Some(line)) = l.next_line().await {
                        c1(false, &line);
                    }
                });
                let r2 = tokio::spawn(async move {
                    let mut l = BufReader::new(err).lines();
                    while let Ok(Some(line)) = l.next_line().await {
                        c2(true, &line);
                    }
                });
                let st = tokio::time::timeout(timeout, child.wait()).await.map_err(|_| SquirrelError::Timeout(format!("{} {}", program.display(), args.join(" "))))??;
                let _ = r1.await;
                let _ = r2.await;
                st.code()
            }
        };
        let stderr_tail = tail.lock().unwrap().join("\n");
        Ok(CliResult { ok: code == Some(0), code, stderr_tail })
    }

    pub fn is_local(&self) -> bool {
        matches!(self, Cli::Local { .. })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct StackRow {
    pub project: String,
    pub config_files: Vec<String>,
    pub working_dir: Option<String>,
    pub services: Vec<String>,
    pub containers: Vec<String>,
    pub container_names: Vec<String>,
    pub running: usize,
    pub total: usize,
    /// `running`, `partial`, `stopped`
    pub status: String,
}

/// Group containers by compose project (one-off `run` containers excluded).
pub fn stacks(rows: &[ContainerRow]) -> Vec<StackRow> {
    let mut by: BTreeMap<String, Vec<&ContainerRow>> = BTreeMap::new();
    for r in rows {
        if let Some(p) = &r.compose_project {
            if r.labels.get("com.docker.compose.oneoff").is_some_and(|v| v.eq_ignore_ascii_case("true")) {
                continue;
            }
            by.entry(p.clone()).or_default().push(r);
        }
    }
    by.into_iter()
        .map(|(project, cs)| {
            let services: BTreeSet<String> = cs.iter().filter_map(|c| c.compose_service.clone()).collect();
            let running = cs.iter().filter(|c| c.state == "running").count();
            let total = cs.len();
            let first = cs.iter().find(|c| !c.compose_files.is_empty());
            StackRow {
                config_files: first.map(|c| c.compose_files.clone()).unwrap_or_default(),
                working_dir: cs.iter().find_map(|c| c.compose_working_dir.clone()),
                services: services.into_iter().collect(),
                containers: cs.iter().map(|c| c.id.clone()).collect(),
                container_names: cs.iter().map(|c| c.name.clone()).collect(),
                running,
                total,
                status: if running == total { "running" } else if running == 0 { "stopped" } else { "partial" }.into(),
                project,
            }
        })
        .collect()
}

/// `compose -p <p> [--project-directory <d>] -f <f>… <verb args>`, validated.
pub fn compose_argv(project: &str, files: &[String], working_dir: Option<&str>, verb: &[&str]) -> Result<Vec<String>> {
    let mut a = vec!["compose".to_string(), "-p".into(), validate::project_name(project)?.to_string()];
    if let Some(d) = working_dir.filter(|d| !d.is_empty()) {
        a.push("--project-directory".into());
        a.push(validate::local_path(d)?.to_string());
    }
    if files.is_empty() {
        return Err(SquirrelError::invalid(format!("stack {project} has no compose file label; open its folder to manage it")));
    }
    for f in files {
        a.push("-f".into());
        a.push(validate::compose_path(f)?.to_string());
    }
    a.extend(verb.iter().map(|s| s.to_string()));
    Ok(a)
}

pub fn verb_for(action: &str, remove_volumes: bool) -> Result<Vec<&'static str>> {
    Ok(match action {
        "up" => vec!["up", "-d"],
        "down" if remove_volumes => vec!["down", "--volumes"],
        "down" => vec!["down"],
        "pull" => vec!["pull"],
        "restart" => vec!["restart"],
        "stop" => vec!["stop"],
        "start" => vec!["start"],
        other => return Err(SquirrelError::invalid(format!("unknown stack action {other}"))),
    })
}

pub const COMPOSE_CAP: u64 = 1 << 20;

pub fn read_local(path: &str) -> Result<String> {
    let p = validate::compose_path(path)?;
    let meta = std::fs::metadata(p).map_err(|e| SquirrelError::Other(format!("{p}: {e}")))?;
    if meta.len() > COMPOSE_CAP {
        return Err(SquirrelError::TooLarge { what: p.into(), limit: COMPOSE_CAP as usize });
    }
    Ok(std::fs::read_to_string(p)?)
}

fn backup_name(path: &str) -> String {
    let clean: String = path.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
    format!("{}-{}", crate::time::now_ms(), clean.trim_matches('_'))
}

/// Write a compose file atomically; the old text is kept under
/// `<data>/squirrel/compose-backups/`. Returns the backup path.
pub fn write_local(data_dir: &Path, path: &str, text: &str) -> Result<Option<PathBuf>> {
    let p = Path::new(validate::compose_path(path)?);
    if text.len() as u64 > COMPOSE_CAP {
        return Err(SquirrelError::TooLarge { what: "compose text".into(), limit: COMPOSE_CAP as usize });
    }
    let backup = if p.exists() {
        let dir = data_dir.join("squirrel/compose-backups");
        std::fs::create_dir_all(&dir)?;
        let b = dir.join(backup_name(path));
        std::fs::copy(p, &b)?;
        Some(b)
    } else {
        None
    };
    let tmp = p.with_extension(format!("mn-tmp-{}", uuid::Uuid::new_v4().simple()));
    std::fs::write(&tmp, text)?;
    if let Ok(m) = std::fs::metadata(p) {
        let _ = std::fs::set_permissions(&tmp, m.permissions());
    }
    std::fs::rename(&tmp, p)?;
    Ok(backup)
}

pub async fn read_remote(link: &SshLink, path: &str) -> Result<String> {
    let p = validate::compose_path(path)?;
    let sftp = link.sftp().await?;
    let size = sftp.metadata(p).await.map_err(|e| SquirrelError::Ssh(e.to_string()))?.size.unwrap_or(0);
    if size > COMPOSE_CAP {
        return Err(SquirrelError::TooLarge { what: p.into(), limit: COMPOSE_CAP as usize });
    }
    let b = sftp.read(p).await.map_err(|e| SquirrelError::Ssh(e.to_string()))?;
    String::from_utf8(b).map_err(|_| SquirrelError::Other(format!("{p} is not UTF-8")))
}

pub async fn write_remote(link: &SshLink, data_dir: &Path, path: &str, text: &str) -> Result<Option<PathBuf>> {
    use tokio::io::AsyncWriteExt;
    let p = validate::compose_path(path)?;
    let old = read_remote(link, p).await.ok();
    let backup = match old {
        Some(t) => {
            let dir = data_dir.join("squirrel/compose-backups");
            std::fs::create_dir_all(&dir)?;
            let b = dir.join(format!("remote-{}", backup_name(&format!("{}{}", link.profile.host, p))));
            std::fs::write(&b, t)?;
            Some(b)
        }
        None => None,
    };
    let sftp = link.sftp().await?;
    let tmp = format!("{p}.mn-tmp");
    let mut f = sftp.create(&tmp).await.map_err(|e| SquirrelError::Ssh(e.to_string()))?;
    f.write_all(text.as_bytes()).await?;
    f.shutdown().await?;
    if sftp.try_exists(p).await.unwrap_or(false) {
        sftp.remove_file(p).await.map_err(|e| SquirrelError::Ssh(e.to_string()))?;
    }
    sftp.rename(&tmp, p).await.map_err(|e| SquirrelError::Ssh(e.to_string()))?;
    Ok(backup)
}

pub fn templates_list() -> Vec<Value> {
    templates::catalog()
        .into_iter()
        .filter(|t| t.kind == TemplateKind::App)
        .map(|t| json!({"id": t.id, "name": t.name, "summary": t.summary, "runtime_image": t.runtime_image, "notes": t.notes, "defaults": t.defaults}))
        .collect()
}

fn port_of(p: &mut TemplateParams, set: Option<u16>) -> Option<u16> {
    let slot: Option<&mut Option<u16>> = match p {
        TemplateParams::Node(x) => Some(&mut x.port),
        TemplateParams::Python(x) => Some(&mut x.port),
        TemplateParams::Rust(x) => Some(&mut x.port),
        TemplateParams::Go(x) => Some(&mut x.port),
        TemplateParams::Bun(x) => Some(&mut x.port),
        TemplateParams::Deno(x) => Some(&mut x.port),
        TemplateParams::StaticSite(x) => {
            if let Some(s) = set {
                x.port = s;
            }
            return Some(x.port);
        }
        TemplateParams::Sandbox(_) => None,
    };
    let slot = slot?;
    if set.is_some() {
        *slot = set;
    }
    *slot
}

fn set_name(p: &mut TemplateParams, name: &str) {
    match p {
        TemplateParams::Node(x) => x.meta.name = name.into(),
        TemplateParams::Python(x) => x.meta.name = name.into(),
        TemplateParams::Rust(x) => x.meta.name = name.into(),
        TemplateParams::Go(x) => x.meta.name = name.into(),
        TemplateParams::Bun(x) => x.meta.name = name.into(),
        TemplateParams::Deno(x) => x.meta.name = name.into(),
        TemplateParams::StaticSite(x) => x.meta.name = name.into(),
        TemplateParams::Sandbox(_) => {}
    }
}

/// The hardened compose file for a single-service stack built from `.`.
pub fn generated_compose(project: &str, template: &str, port: Option<u16>) -> String {
    let mut s = format!(
        "# Generated by Maker's Notebook (Squirrel) from the {template} Wolfi template.\n# Hardened: read-only root filesystem, no capabilities, no privilege\n# escalation, nonroot (65532). The port listens on 127.0.0.1 only; change\n# it deliberately if the service must be reachable from the network.\n# Pin the base images in the Dockerfile before you ship.\nname: {project}\nservices:\n  app:\n    build: .\n    image: {project}:local\n"
    );
    if let Some(p) = port {
        s.push_str(&format!("    ports:\n      - \"127.0.0.1:{p}:{p}\"\n"));
    }
    s.push_str("    read_only: true\n    tmpfs:\n      - /tmp\n    cap_drop:\n      - ALL\n    security_opt:\n      - no-new-privileges:true\n    user: \"65532:65532\"\n    restart: unless-stopped\n");
    s
}

/// Write a new stack folder from a template; refuses to overwrite files.
pub fn create_stack(dir: &str, project: &str, template: &str, port: Option<u16>) -> Result<Value> {
    let dir = Path::new(validate::local_path(dir)?);
    let project = validate::project_name(project)?;
    let id = TemplateId::parse(template).filter(|t| t.kind() == TemplateKind::App).ok_or_else(|| SquirrelError::invalid(format!("unknown app template {template}")))?;
    let mut params = TemplateParams::defaults(id);
    set_name(&mut params, project);
    let port = port_of(&mut params, port);
    let rendered = templates::render(&params, &Pins::new()).map_err(|e| SquirrelError::invalid(e.to_string()))?;
    let mut files: Vec<(String, String)> = rendered.files.iter().map(|f| (f.path.clone(), f.text.clone())).collect();
    files.push(("compose.yaml".into(), generated_compose(project, template, port)));
    for (p, _) in &files {
        if dir.join(p).exists() {
            return Err(SquirrelError::refused(format!("{} already exists; pick an empty folder", dir.join(p).display())));
        }
    }
    std::fs::create_dir_all(dir)?;
    for (p, t) in &files {
        let full = dir.join(p);
        if let Some(d) = full.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(full, t)?;
    }
    let lint = mn_containers::lint(rendered.dockerfile());
    Ok(json!({
        "dir": dir,
        "compose": dir.join("compose.yaml"),
        "files": files.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>(),
        "lint": lint,
        "notes": rendered.notes,
    }))
}
