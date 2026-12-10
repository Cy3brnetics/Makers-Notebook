//! Run a helper program: fixed argv, no shell, stdin fed from a buffer,
//! stdout/stderr captured, killed at a deadline.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::{Result, VoiceError};

/// Cap on captured stdout (a minute of 22 kHz mono is ~2.6 MB).
pub const MAX_STDOUT: usize = 32 * 1024 * 1024;

pub struct Output {
    pub stdout: Vec<u8>,
}

pub fn run(program: &Path, args: &[String], stdin: Option<&[u8]>, timeout: Duration) -> Result<Output> {
    let name = program.display().to_string();
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| VoiceError::Spawn { program: name.clone(), message: e.to_string() })?;

    let writer = stdin.map(|data| {
        let mut pipe = child.stdin.take().expect("piped stdin");
        let data = data.to_vec();
        std::thread::spawn(move || {
            let _ = pipe.write_all(&data);
        })
    });
    let mut out_pipe = child.stdout.take().expect("piped stdout");
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out_pipe.by_ref().take(MAX_STDOUT as u64).read_to_end(&mut buf);
        // Drain anything past the cap so the child does not block.
        let _ = std::io::copy(&mut out_pipe, &mut std::io::sink());
        buf
    });
    let mut err_pipe = child.stderr.take().expect("piped stderr");
    let err_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = err_pipe.by_ref().take(64 * 1024).read_to_end(&mut buf);
        let _ = std::io::copy(&mut err_pipe, &mut std::io::sink());
        buf
    });

    let start = Instant::now();
    let status = loop {
        match child.try_wait()? {
            Some(s) => break s,
            None if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(VoiceError::Timeout { program: name, ms: timeout.as_millis() as u64 });
            }
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    };
    if let Some(w) = writer {
        let _ = w.join();
    }
    let stdout = reader.join().unwrap_or_default();
    let stderr = String::from_utf8_lossy(&err_reader.join().unwrap_or_default()).trim().to_string();
    if !status.success() {
        return Err(VoiceError::Failed { program: name, status: status.to_string(), stderr });
    }
    Ok(Output { stdout })
}

/// Run and return stdout+stderr as text, `None` when the program cannot run.
/// Used for `--help`/`--version` probes, which some tools print to stderr
/// or exit non-zero for.
pub fn probe_text(program: &Path, args: &[&str]) -> Option<String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let mut o = child.stdout.take()?;
    let mut e = child.stderr.take()?;
    let ro = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = o.by_ref().take(256 * 1024).read_to_end(&mut s);
        s
    });
    let re = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = e.by_ref().take(256 * 1024).read_to_end(&mut s);
        s
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() > Duration::from_secs(3) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(_) => return None,
        }
    }
    let mut text = String::from_utf8_lossy(&ro.join().ok()?).into_owned();
    text.push_str(&String::from_utf8_lossy(&re.join().ok()?));
    Some(text)
}

/// Find an executable on PATH (no shell, no `which`).
pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(name)).find(|p| is_executable(p))
}

pub fn is_executable(p: &Path) -> bool {
    match std::fs::metadata(p) {
        #[cfg(unix)]
        Ok(m) => {
            use std::os::unix::fs::PermissionsExt;
            m.is_file() && m.permissions().mode() & 0o111 != 0
        }
        #[cfg(not(unix))]
        Ok(m) => m.is_file(),
        Err(_) => false,
    }
}
