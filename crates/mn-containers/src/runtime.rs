//! Find a container runtime (docker, then podman) and explain what to do
//! when there is none. Every call is the runtime's CLI with a fixed argv and
//! a timeout; no shell is involved.

use serde::Serialize;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeKind {
    Docker,
    Podman,
}

impl RuntimeKind {
    pub fn name(&self) -> &'static str {
        match self {
            RuntimeKind::Docker => "docker",
            RuntimeKind::Podman => "podman",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Runtime {
    pub kind: RuntimeKind,
    pub program: PathBuf,
    /// Server (docker) or client (podman) version.
    pub version: String,
    /// Rootless docker or podman: container uids map to the user's subuids.
    pub rootless: bool,
    /// SELinux is enforcing: bind mounts of the private run folder get `:Z`.
    pub selinux: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RuntimeStatus {
    Ready(Runtime),
    NotInstalled { explanation: String },
    NotRunning { kind: RuntimeKind, program: PathBuf, explanation: String },
}

impl RuntimeStatus {
    pub fn runtime(&self) -> Option<&Runtime> {
        match self {
            RuntimeStatus::Ready(r) => Some(r),
            _ => None,
        }
    }

    /// What to tell the user when the runtime is not usable.
    pub fn explanation(&self) -> Option<String> {
        match self {
            RuntimeStatus::Ready(_) => None,
            RuntimeStatus::NotInstalled { explanation } | RuntimeStatus::NotRunning { explanation, .. } => Some(explanation.clone()),
        }
    }
}

const NOT_INSTALLED: &str = "No container runtime found (neither docker nor podman is on PATH). The sandbox and image builds need Docker Engine or Podman; nothing is run on the host instead. Install one: Arch `sudo pacman -S docker` (then `sudo systemctl enable --now docker` and join the docker group, or use rootless Docker) or `sudo pacman -S podman`; Debian/Ubuntu `sudo apt install docker.io` or `podman`; Fedora `sudo dnf install podman`; macOS and Windows: Docker Desktop or Podman Desktop.";

/// Output of a finished (or timed-out) command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CmdOut {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

impl CmdOut {
    pub fn ok(&self) -> bool {
        self.code == Some(0) && !self.timed_out
    }

    /// The first non-empty stderr line (or stdout's), for messages.
    pub fn first_error(&self) -> String {
        self.stderr.lines().chain(self.stdout.lines()).map(str::trim).find(|l| !l.is_empty()).unwrap_or("no output").to_string()
    }
}

/// Run `program args…` with no shell, a clean stdin (or `input`) and a timeout.
pub fn run_cmd(program: &Path, args: &[&str], timeout: Duration, input: Option<&[u8]>) -> std::io::Result<CmdOut> {
    let mut child = Command::new(program).args(args).stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    if let (Some(data), Some(mut stdin)) = (input, child.stdin.take()) {
        let data = data.to_vec();
        std::thread::spawn(move || {
            let _ = stdin.write_all(&data);
        });
    }
    let mut out = child.stdout.take().expect("piped");
    let mut err = child.stderr.take().expect("piped");
    let to = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = out.read_to_end(&mut b);
        b
    });
    let te = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = err.read_to_end(&mut b);
        b
    });
    let start = Instant::now();
    let mut timed_out = false;
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break Some(s);
        }
        if start.elapsed() > timeout {
            timed_out = true;
            let _ = child.kill();
            break child.wait().ok();
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let stdout = String::from_utf8_lossy(&to.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&te.join().unwrap_or_default()).into_owned();
    Ok(CmdOut { code: status.and_then(|s| s.code()), stdout, stderr, timed_out })
}

fn find_in_path(path: &OsStr, name: &str) -> Option<PathBuf> {
    for dir in std::env::split_paths(path) {
        let p = dir.join(name);
        if is_executable(&p) {
            return Some(p);
        }
        #[cfg(windows)]
        {
            let exe = dir.join(format!("{name}.exe"));
            if exe.is_file() {
                return Some(exe);
            }
        }
    }
    None
}

#[cfg(unix)]
fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(p: &Path) -> bool {
    p.is_file()
}

fn selinux_enforcing() -> bool {
    std::fs::read_to_string("/sys/fs/selinux/enforce").map(|s| s.trim() == "1").unwrap_or(false)
}

const PROBE: Duration = Duration::from_secs(15);

fn probe(kind: RuntimeKind, program: &Path) -> Result<Runtime, String> {
    match kind {
        RuntimeKind::Docker => {
            let v = run_cmd(program, &["version", "--format", "{{.Server.Version}}"], PROBE, None).map_err(|e| e.to_string())?;
            if !v.ok() || v.stdout.trim().is_empty() {
                return Err(if v.timed_out { "docker did not answer within 15 s".into() } else { v.first_error() });
            }
            let info = run_cmd(program, &["info", "--format", "{{json .SecurityOptions}}"], PROBE, None).ok();
            let rootless = info.is_some_and(|i| i.stdout.contains("rootless"));
            Ok(Runtime { kind, program: program.to_path_buf(), version: v.stdout.trim().to_string(), rootless, selinux: selinux_enforcing() })
        }
        RuntimeKind::Podman => {
            let v = run_cmd(program, &["version", "--format", "{{.Client.Version}}"], PROBE, None).map_err(|e| e.to_string())?;
            if !v.ok() || v.stdout.trim().is_empty() {
                return Err(if v.timed_out { "podman did not answer within 15 s".into() } else { v.first_error() });
            }
            let info = run_cmd(program, &["info", "--format", "{{.Host.Security.Rootless}}"], PROBE, None).map_err(|e| e.to_string())?;
            if !info.ok() {
                return Err(info.first_error());
            }
            Ok(Runtime { kind, program: program.to_path_buf(), version: v.stdout.trim().to_string(), rootless: info.stdout.trim() == "true", selinux: selinux_enforcing() })
        }
    }
}

/// Docker first, then Podman, from `PATH`. `MN_CONTAINER_RUNTIME=podman`
/// (or `docker`) picks one.
pub fn detect_runtime() -> RuntimeStatus {
    let path = std::env::var_os("PATH").unwrap_or_default();
    match std::env::var("MN_CONTAINER_RUNTIME").ok().as_deref() {
        Some("podman") => detect_order(&path, &[RuntimeKind::Podman]),
        Some("docker") => detect_order(&path, &[RuntimeKind::Docker]),
        _ => detect_runtime_in(&path),
    }
}

/// [`detect_runtime`] with an explicit `PATH` (for tests and sandboxed callers).
pub fn detect_runtime_in(path: &OsStr) -> RuntimeStatus {
    detect_order(path, &[RuntimeKind::Docker, RuntimeKind::Podman])
}

fn detect_order(path: &OsStr, order: &[RuntimeKind]) -> RuntimeStatus {
    let mut first_failure: Option<RuntimeStatus> = None;
    for kind in order {
        let Some(program) = find_in_path(path, kind.name()) else { continue };
        match probe(*kind, &program) {
            Ok(r) => return RuntimeStatus::Ready(r),
            Err(detail) => {
                if first_failure.is_none() {
                    let explanation = match kind {
                        RuntimeKind::Docker => format!(
                            "Docker is installed ({}) but its daemon is not reachable: {detail}. Start it with `sudo systemctl start docker`, and check that your user may use it (`docker info`: the docker group, or rootless Docker). Podman works too.",
                            program.display()
                        ),
                        RuntimeKind::Podman => format!("Podman is installed ({}) but `podman info` failed: {detail}. Try `podman system migrate`, or check the podman service.", program.display()),
                    };
                    first_failure = Some(RuntimeStatus::NotRunning { kind: *kind, program: program.clone(), explanation });
                }
            }
        }
    }
    first_failure.unwrap_or(RuntimeStatus::NotInstalled { explanation: NOT_INSTALLED.into() })
}

impl Runtime {
    /// Run the CLI with a fixed argv.
    pub fn cmd(&self, args: &[&str], timeout: Duration) -> Result<CmdOut, String> {
        run_cmd(&self.program, args, timeout, None).map_err(|e| format!("{}: {e}", self.program.display()))
    }

    pub fn image_exists(&self, tag: &str) -> bool {
        self.cmd(&["image", "inspect", "--format", "{{.Id}}", tag], Duration::from_secs(30)).is_ok_and(|o| o.ok())
    }

    /// Image size in bytes, as the runtime reports it.
    pub fn image_size(&self, tag: &str) -> Option<u64> {
        self.cmd(&["image", "inspect", "--format", "{{.Size}}", tag], Duration::from_secs(30)).ok().filter(|o| o.ok()).and_then(|o| o.stdout.trim().parse().ok())
    }

    /// `build -f <context>/<dockerfile> -t <tag> --label k=v … <context>`.
    /// Returns the build log on success and the log tail as the error otherwise.
    /// Builds can take minutes and need network for base images and packages.
    pub fn build(&self, context: &Path, dockerfile: &str, tag: &str, labels: &BTreeMap<String, String>) -> Result<String, String> {
        let file = context.join(dockerfile);
        let file_s = file.to_string_lossy().to_string();
        let ctx = context.to_string_lossy().to_string();
        let mut args: Vec<String> = vec!["build".into()];
        if self.kind == RuntimeKind::Docker {
            args.push("--progress=plain".into());
        }
        args.extend(["--file".into(), file_s, "--tag".into(), tag.into()]);
        for (k, v) in labels {
            args.push("--label".into());
            args.push(format!("{k}={v}"));
        }
        args.push(ctx);
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = self.cmd(&refs, Duration::from_secs(45 * 60))?;
        let log = format!("{}{}", out.stdout, out.stderr);
        if out.ok() {
            Ok(log)
        } else {
            let tail: Vec<&str> = log.lines().rev().take(40).collect();
            Err(tail.into_iter().rev().collect::<Vec<_>>().join("\n"))
        }
    }
}
