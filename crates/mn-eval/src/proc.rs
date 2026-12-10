//! Child processes with a timeout (fixed argv, no shell).

use std::io::Read;
use std::process::Command;
use std::time::{Duration, Instant};

pub struct Output {
    pub stdout: String,
    pub stderr: String,
    pub success: bool,
}

/// Spawn `cmd` (stdout/stderr must be piped), read both, kill it after `timeout`.
pub fn run_with_timeout(mut cmd: Command, timeout: Duration) -> Result<Output, String> {
    let mut child = cmd.spawn().map_err(|e| format!("could not start: {e}"))?;
    let mut so = child.stdout.take();
    let mut se = child.stderr.take();
    let h1 = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(o) = so.as_mut() {
            let _ = o.read_to_string(&mut s);
        }
        s
    });
    let h2 = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(o) = se.as_mut() {
            let _ = o.read_to_string(&mut s);
        }
        s
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let (stdout, stderr) = (h1.join().unwrap_or_default(), h2.join().unwrap_or_default());
    match status {
        None => Err(format!("timed out after {} s", timeout.as_secs())),
        Some(s) => Ok(Output { stdout, stderr, success: s.success() }),
    }
}
