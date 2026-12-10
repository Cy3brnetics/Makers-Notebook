//! Optional external programs: found on `PATH` at run time (cached), run
//! without a shell from a fixed argv, in a private job directory, with a
//! minimal environment and a kill-on-expiry timeout.

use crate::ctx::Ctx;
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The programs this crate may run, and what each is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tool {
    Magick,
    Exiftool,
    Potrace,
    RsvgConvert,
    Zbarimg,
    Ffmpeg,
    Ffprobe,
    Tesseract,
    Pdftoppm,
}

impl Tool {
    pub fn exe(self) -> &'static str {
        match self {
            Tool::Magick => "magick",
            Tool::Exiftool => "exiftool",
            Tool::Potrace => "potrace",
            Tool::RsvgConvert => "rsvg-convert",
            Tool::Zbarimg => "zbarimg",
            Tool::Ffmpeg => "ffmpeg",
            Tool::Ffprobe => "ffprobe",
            Tool::Tesseract => "tesseract",
            Tool::Pdftoppm => "pdftoppm",
        }
    }

    /// Package hint for the "install X" message.
    pub fn package(self) -> &'static str {
        match self {
            Tool::Magick => "ImageMagick 7",
            Tool::Exiftool => "exiftool (perl-image-exiftool)",
            Tool::Potrace => "potrace",
            Tool::RsvgConvert => "librsvg (rsvg-convert)",
            Tool::Zbarimg => "zbar (zbarimg)",
            Tool::Ffmpeg | Tool::Ffprobe => "ffmpeg",
            Tool::Tesseract => "tesseract",
            Tool::Pdftoppm => "poppler (pdftoppm)",
        }
    }

    pub const ALL: [Tool; 9] = [
        Tool::Magick,
        Tool::Exiftool,
        Tool::Potrace,
        Tool::RsvgConvert,
        Tool::Zbarimg,
        Tool::Ffmpeg,
        Tool::Ffprobe,
        Tool::Tesseract,
        Tool::Pdftoppm,
    ];
}

/// Directories searched after `PATH` (exiftool lives in vendor_perl on Arch).
const EXTRA_DIRS: &[&str] = &["/usr/bin/vendor_perl", "/usr/local/bin", "/opt/homebrew/bin", "/usr/bin", "/bin"];

fn cache() -> &'static Mutex<HashMap<Tool, Option<PathBuf>>> {
    static C: OnceLock<Mutex<HashMap<Tool, Option<PathBuf>>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Absolute path of the program, or `None` when not installed. Cached.
pub fn find(tool: Tool) -> Option<PathBuf> {
    let mut c = cache().lock().unwrap_or_else(|e| e.into_inner());
    c.entry(tool)
        .or_insert_with(|| {
            let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
            dirs.extend(EXTRA_DIRS.iter().map(PathBuf::from));
            dirs.into_iter().filter(|d| d.is_absolute()).map(|d| d.join(tool.exe())).find(|p| is_executable(p))
        })
        .clone()
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        p.metadata().map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

/// `find` or the "install X" error.
pub fn require(tool: Tool, purpose: &str) -> Result<PathBuf, String> {
    find(tool).ok_or_else(|| format!("{purpose} needs {}; install {} and try again", tool.exe(), tool.package()))
}

/// Which optional programs are present (for the UI and `image_tools_status`).
pub fn status() -> serde_json::Value {
    let mut m = serde_json::Map::new();
    for t in Tool::ALL {
        m.insert(t.exe().into(), serde_json::json!({ "installed": find(t).is_some(), "package": t.package() }));
    }
    serde_json::Value::Object(m)
}

#[derive(Debug)]
pub struct Output {
    pub status: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.status == Some(0)
    }
    pub fn stderr_text(&self) -> String {
        let s = String::from_utf8_lossy(&self.stderr);
        s.chars().take(600).collect::<String>().trim().to_string()
    }
}

/// Cap on captured stdout/stderr.
const MAX_CAPTURE: u64 = 16 * 1024 * 1024;

/// Run `exe args...` in `cwd` with a minimal environment and `timeout`.
/// The child is killed when the timeout expires.
pub fn run(
    ctx: &Ctx,
    tool: Tool,
    args: &[OsString],
    cwd: &Path,
    timeout: Option<Duration>,
) -> Result<Output, String> {
    let exe = require(tool, tool.exe())?;
    let mut cmd = Command::new(&exe);
    cmd.args(args).current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.env_clear();
    if let Some(p) = std::env::var_os("PATH") {
        cmd.env("PATH", p);
    }
    cmd.env("HOME", cwd).env("TMPDIR", cwd).env("LC_ALL", "C.UTF-8").env("LANG", "C.UTF-8");
    // zbarimg loads images through ImageMagick, so every child gets the policy.
    let policy_dir = magick_policy_dir(ctx)?;
    cmd.env("MAGICK_CONFIGURE_PATH", &policy_dir)
        .env("MAGICK_TEMPORARY_PATH", cwd)
        .env("MAGICK_MEMORY_LIMIT", "256MiB")
        .env("MAGICK_MAP_LIMIT", "512MiB")
        .env("MAGICK_DISK_LIMIT", "1GiB")
        .env("MAGICK_AREA_LIMIT", "128MP")
        .env("MAGICK_TIME_LIMIT", "60")
        .env("MAGICK_THREAD_LIMIT", "2");
    run_command(cmd, timeout.unwrap_or(ctx.limits.process_timeout), tool.exe())
}

/// Spawn, drain pipes on threads, poll for exit, kill on timeout.
pub(crate) fn run_command(mut cmd: Command, timeout: Duration, name: &str) -> Result<Output, String> {
    let mut child = cmd.spawn().map_err(|e| format!("could not start {name}: {e}"))?;
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let t_out = std::thread::spawn(move || {
        let mut v = Vec::new();
        if let Some(p) = out_pipe.as_mut() {
            let _ = p.take(MAX_CAPTURE).read_to_end(&mut v);
        }
        v
    });
    let t_err = std::thread::spawn(move || {
        let mut v = Vec::new();
        if let Some(p) = err_pipe.as_mut() {
            let _ = p.take(MAX_CAPTURE).read_to_end(&mut v);
        }
        v
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{name} took longer than {} s and was stopped", timeout.as_secs_f32()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(e) => return Err(format!("{name}: {e}")),
        }
    };
    let stdout = t_out.join().unwrap_or_default();
    let stderr = t_err.join().unwrap_or_default();
    Ok(Output { status: status.code(), stdout, stderr })
}

/// Strict ImageMagick policy: no network, no script-like coders, no
/// ghostscript, no SVG/MVG/MSL, no `@file` indirection, tight resources.
pub const MAGICK_POLICY: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE policymap [
<!ELEMENT policymap (policy)*>
<!ATTLIST policymap xmlns CDATA #FIXED "">
<!ELEMENT policy EMPTY>
<!ATTLIST policy xmlns CDATA #FIXED "" domain NMTOKEN #REQUIRED name NMTOKEN #IMPLIED pattern CDATA #IMPLIED rights NMTOKEN #IMPLIED stealth NMTOKEN #IMPLIED value CDATA #IMPLIED>
]>
<policymap>
  <policy domain="resource" name="memory" value="256MiB"/>
  <policy domain="resource" name="map" value="512MiB"/>
  <policy domain="resource" name="width" value="16KP"/>
  <policy domain="resource" name="height" value="16KP"/>
  <policy domain="resource" name="list-length" value="64"/>
  <policy domain="resource" name="area" value="128MP"/>
  <policy domain="resource" name="disk" value="1GiB"/>
  <policy domain="resource" name="time" value="60"/>
  <policy domain="resource" name="thread" value="2"/>
  <policy domain="delegate" rights="none" pattern="*"/>
  <policy domain="filter" rights="none" pattern="*"/>
  <policy domain="module" rights="none" pattern="{PS,PS2,PS3,EPS,EPI,EPSF,EPSI,EPT,PDF,PDFA,XPS,PCL,AI}"/>
  <policy domain="module" rights="none" pattern="{MVG,MSL,SVG,MSVG,RSVG,TEXT,LABEL,CAPTION,PANGO,URL,HTTP,HTTPS,FTP,EPHEMERAL,SHOW,WIN,X,VID,PLASMA,INLINE,HTML,MAGICK}"/>
  <policy domain="coder" rights="none" pattern="{PS,PS2,PS3,EPS,EPI,EPSF,EPSI,EPT,PDF,PDFA,XPS,PCL,AI}"/>
  <policy domain="coder" rights="none" pattern="{MVG,MSL,SVG,MSVG,RSVG,TEXT,LABEL,CAPTION,PANGO,URL,HTTP,HTTPS,FTP,EPHEMERAL,SHOW,WIN,X,VID,PLASMA,INLINE,HTML,MAGICK}"/>
  <policy domain="path" rights="none" pattern="@*"/>
  <policy domain="system" name="shred" value="1"/>
  <policy domain="system" name="precision" value="6"/>
  <policy domain="cache" name="shared-secret" value="mn-imaging" stealth="true"/>
</policymap>
"#;

/// The private config dir holding [`MAGICK_POLICY`] (written once per run).
pub fn magick_policy_dir(ctx: &Ctx) -> Result<PathBuf, String> {
    let dir = ctx.work_dir.join("magick");
    let file = dir.join("policy.xml");
    let current = std::fs::read_to_string(&file).ok();
    if current.as_deref() != Some(MAGICK_POLICY) {
        std::fs::create_dir_all(&dir).map_err(|e| format!("magick policy dir: {e}"))?;
        std::fs::write(&file, MAGICK_POLICY).map_err(|e| format!("magick policy: {e}"))?;
    }
    Ok(dir)
}

/// Resource limits repeated on the command line (they can only lower the policy).
pub fn magick_limit_args() -> Vec<OsString> {
    [
        "-limit", "memory", "256MiB", "-limit", "map", "512MiB", "-limit", "disk", "1GiB", "-limit", "area", "128MP", "-limit",
        "width", "16KP", "-limit", "height", "16KP", "-limit", "time", "60",
    ]
    .iter()
    .map(OsString::from)
    .collect()
}

pub fn os(v: &[&str]) -> Vec<OsString> {
    v.iter().map(OsString::from).collect()
}
