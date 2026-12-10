//! Host terminal (roadmap Phase 5: "Embedded host PTY terminal"): spawns the
//! user's shell on a pseudo-terminal and streams its output.

pub mod env;

use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};

#[derive(Debug, thiserror::Error)]
pub enum PtyError {
    #[error("pty: {0}")]
    Pty(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

fn e<E: std::fmt::Display>(x: E) -> PtyError {
    PtyError::Pty(x.to_string())
}

/// The user's login shell (`$SHELL`), falling back to `/bin/sh`
/// (`cmd.exe` on Windows).
pub fn default_shell() -> String {
    if cfg!(windows) {
        std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into())
    } else {
        std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into())
    }
}

pub struct Pty {
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Mutex<Box<dyn Write + Send>>,
    child: Mutex<Box<dyn Child + Send + Sync>>,
}

impl Pty {
    /// Spawn `shell` in `cwd`. `on_output` gets bytes as they arrive and
    /// `None` once when the shell exits.
    pub fn spawn(
        shell: &str,
        args: &[&str],
        cwd: &Path,
        cols: u16,
        rows: u16,
        on_output: impl Fn(Option<Vec<u8>>) + Send + 'static,
    ) -> Result<Arc<Self>, PtyError> {
        let pair = native_pty_system()
            .openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })
            .map_err(e)?;
        let mut cmd = CommandBuilder::new(shell);
        cmd.args(args);
        cmd.cwd(cwd);
        // Not the app's whole environment: a shell started from an app that was
        // itself started by an agent must not look like part of that session.
        cmd.env_clear();
        for (k, v) in env::scrubbed_env() {
            cmd.env(k, v);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        let child = pair.slave.spawn_command(cmd).map_err(e)?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(e)?;
        let writer = pair.master.take_writer().map_err(e)?;
        std::thread::Builder::new().name("pty-reader".into()).spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => on_output(Some(buf[..n].to_vec())),
                }
            }
            on_output(None);
        })?;
        Ok(Arc::new(Pty { master: Mutex::new(pair.master), writer: Mutex::new(writer), child: Mutex::new(child) }))
    }

    pub fn write(&self, data: &[u8]) -> Result<(), PtyError> {
        let mut w = self.writer.lock().unwrap();
        w.write_all(data)?;
        w.flush()?;
        Ok(())
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), PtyError> {
        self.master.lock().unwrap().resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 }).map_err(e)
    }

    pub fn kill(&self) {
        let _ = self.child.lock().unwrap().kill();
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.kill();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_for(buf: &Arc<Mutex<Vec<u8>>>, needle: &str) -> bool {
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            if String::from_utf8_lossy(&buf.lock().unwrap()).contains(needle) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn runs_commands_resizes_and_reports_exit() {
        let d = std::env::temp_dir();
        let buf = Arc::new(Mutex::new(Vec::new()));
        let ended = Arc::new(Mutex::new(false));
        let (b, en) = (buf.clone(), ended.clone());
        let p = Pty::spawn("/bin/sh", &[], &d, 80, 24, move |o| match o {
            Some(x) => b.lock().unwrap().extend(x),
            None => *en.lock().unwrap() = true,
        })
        .unwrap();
        p.write(b"echo PTY$((20+22)); stty size\n").unwrap();
        assert!(wait_for(&buf, "PTY42"), "{}", String::from_utf8_lossy(&buf.lock().unwrap()));
        assert!(wait_for(&buf, "24 80"));
        p.resize(132, 40).unwrap();
        p.write(b"stty size; pwd\n").unwrap();
        assert!(wait_for(&buf, "40 132"));
        p.write(b"exit\n").unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        while !*ended.lock().unwrap() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(*ended.lock().unwrap(), "exit not reported");
    }

    #[test]
    fn shell_does_not_inherit_agent_session_variables() {
        // Set for this process only; the shell must not see them, but keeps HOME/PATH.
        std::env::set_var("CLAUDE_CODE_SESSION_ID", "leak-1");
        std::env::set_var("AI_AGENT", "leak-2");
        std::env::set_var("ANTHROPIC_BASE_URL", "leak-3");
        std::env::set_var("MN_PTY_KEEP", "kept");
        let buf = Arc::new(Mutex::new(Vec::new()));
        let b = buf.clone();
        let p = Pty::spawn("/bin/sh", &[], &std::env::temp_dir(), 120, 24, move |o| {
            if let Some(x) = o {
                b.lock().unwrap().extend(x)
            }
        })
        .unwrap();
        p.write(b"echo \"A=[$CLAUDE_CODE_SESSION_ID$AI_AGENT$ANTHROPIC_BASE_URL] K=[$MN_PTY_KEEP] P=${PATH:+set}\"\n").unwrap();
        assert!(wait_for(&buf, "A=[] K=[kept] P=set"), "{}", String::from_utf8_lossy(&buf.lock().unwrap()));
    }
}
