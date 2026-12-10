//! Availability checks. Only commands that cost nothing are run: `--version`,
//! login status, model lists. Never a prompt.

use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum QuotaState {
    Unknown,
    Ok,
    /// Seen in a run's error; `until_ms` from "resets in …" when given.
    Exhausted { until_ms: Option<u64>, message: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Detection {
    pub installed: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    /// `None` when the CLI has no zero-cost way to tell.
    pub logged_in: Option<bool>,
    /// How it is logged in (`claude.ai`, `ChatGPT`, `API key`); never the account name.
    pub auth_method: Option<String>,
    pub quota: QuotaState,
    /// Models the CLI listed (empty when it cannot list them).
    pub models: Vec<String>,
    /// One sentence for the roster card when something is wrong.
    pub problem: Option<String>,
}

impl Detection {
    pub fn missing(program: &str, install_hint: &str) -> Self {
        Detection {
            installed: false,
            path: None,
            version: None,
            logged_in: None,
            auth_method: None,
            quota: QuotaState::Unknown,
            models: Vec::new(),
            problem: Some(format!("`{program}` was not found. {install_hint}")),
        }
    }

    pub fn usable(&self) -> bool {
        self.installed && self.version.is_some() && self.logged_in != Some(false) && !matches!(self.quota, QuotaState::Exhausted { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProbeOutput {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Runs the zero-cost commands. Tests use a fake.
pub trait Probe {
    fn find(&self, program: &str) -> Option<PathBuf>;
    fn run(&self, exe: &Path, args: &[&str]) -> Result<ProbeOutput, String>;
}

/// Where a CLI may be: every `PATH` entry, then the usual install places (a
/// desktop launcher often has a shorter `PATH` than the user's shell).
pub fn candidates(program: &str, path_var: Option<&OsStr>, home: Option<&Path>) -> Vec<PathBuf> {
    if program == "claude" {
        return mn_claude::args::candidates(path_var, home);
    }
    let names: Vec<String> = if cfg!(windows) { vec![format!("{program}.exe"), format!("{program}.cmd")] } else { vec![program.to_string()] };
    let mut dirs: Vec<PathBuf> = path_var.map(|p| std::env::split_paths(p).filter(|d| !d.as_os_str().is_empty()).collect()).unwrap_or_default();
    if let Some(h) = home {
        dirs.extend([h.join(".local/bin"), h.join(".npm-global/bin"), h.join(".bun/bin"), h.join(".cargo/bin")]);
    }
    if cfg!(unix) {
        dirs.extend([PathBuf::from("/usr/local/bin"), PathBuf::from("/usr/bin"), PathBuf::from("/opt/homebrew/bin")]);
    }
    let mut out: Vec<PathBuf> = Vec::new();
    for d in dirs {
        for n in &names {
            let p = d.join(n);
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// First existing candidate.
pub fn find_program(program: &str) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    candidates(program, std::env::var_os("PATH").as_deref(), home.as_deref()).into_iter().find(|p| p.is_file())
}

/// Runs probes with a scrubbed environment, no stdin and a time limit.
pub struct SystemProbe {
    pub timeout: Duration,
}

impl Default for SystemProbe {
    fn default() -> Self {
        Self { timeout: Duration::from_secs(15) }
    }
}

impl Probe for SystemProbe {
    fn find(&self, program: &str) -> Option<PathBuf> {
        find_program(program)
    }

    fn run(&self, exe: &Path, args: &[&str]) -> Result<ProbeOutput, String> {
        let mut cmd = Command::new(exe);
        cmd.args(args).env_clear().envs(crate::env::child_env()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        if let Some(tmp) = std::env::temp_dir().to_str() {
            // Some CLIs look at the working directory (trust prompts, project config).
            cmd.current_dir(tmp);
        }
        let mut child = cmd.spawn().map_err(|e| format!("cannot run {}: {e}", exe.display()))?;
        let (mut out, mut err) = (child.stdout.take(), child.stderr.take());
        let t_out = std::thread::spawn(move || read_capped(out.as_mut()));
        let t_err = std::thread::spawn(move || read_capped(err.as_mut()));
        let start = Instant::now();
        let status = loop {
            if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
                break Some(s);
            }
            if start.elapsed() > self.timeout {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(Duration::from_millis(25));
        };
        let (stdout, stderr) = (t_out.join().unwrap_or_default(), t_err.join().unwrap_or_default());
        match status {
            None => Err(format!("{} did not answer within {} s", exe.display(), self.timeout.as_secs())),
            Some(s) => Ok(ProbeOutput { ok: s.success(), stdout, stderr }),
        }
    }
}

fn read_capped<R: Read>(r: Option<&mut R>) -> String {
    let mut buf = Vec::new();
    if let Some(r) = r {
        let _ = r.take(256 * 1024).read_to_end(&mut buf);
    }
    String::from_utf8_lossy(&buf).into_owned()
}

/// First token that looks like a version: `2.1.328 (Claude Code)`,
/// `codex-cli 0.170.0`, `1.5.11`.
pub fn parse_version(out: &str) -> Option<String> {
    out.split_whitespace()
        .map(|w| w.trim_start_matches('v').trim_matches(|c: char| c == '(' || c == ')' || c == ','))
        .find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit()) && w.contains('.') && w.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '+'))
        .map(str::to_string)
}

/// The installed + version part every CLI shares.
pub fn base(probe: &dyn Probe, program: &str, install_hint: &str) -> (Detection, Option<PathBuf>) {
    let Some(exe) = probe.find(program) else {
        return (Detection::missing(program, install_hint), None);
    };
    let mut d = Detection::missing(program, install_hint);
    d.installed = true;
    d.problem = None;
    d.path = Some(exe.display().to_string());
    match probe.run(&exe, &["--version"]) {
        Ok(o) => {
            d.version = parse_version(&o.stdout).or_else(|| parse_version(&o.stderr));
            if d.version.is_none() {
                d.problem = Some(format!("`{program} --version` did not report a version"));
            }
        }
        Err(e) => d.problem = Some(e),
    }
    (d, Some(exe))
}

#[cfg(test)]
pub mod fake {
    //! A scripted probe for tests.
    use super::*;
    use std::collections::HashMap;

    #[derive(Default)]
    pub struct FakeProbe {
        pub found: Vec<String>,
        /// `"prog arg1 arg2"` → output.
        pub answers: HashMap<String, Result<ProbeOutput, String>>,
    }

    impl FakeProbe {
        pub fn with(mut self, program: &str) -> Self {
            self.found.push(program.to_string());
            self
        }
        pub fn answer(mut self, cmd: &str, ok: bool, stdout: &str, stderr: &str) -> Self {
            self.answers.insert(cmd.to_string(), Ok(ProbeOutput { ok, stdout: stdout.into(), stderr: stderr.into() }));
            self
        }
        pub fn fail(mut self, cmd: &str, err: &str) -> Self {
            self.answers.insert(cmd.to_string(), Err(err.into()));
            self
        }
    }

    impl Probe for FakeProbe {
        fn find(&self, program: &str) -> Option<PathBuf> {
            self.found.iter().any(|p| p == program).then(|| PathBuf::from(format!("/usr/bin/{program}")))
        }
        fn run(&self, exe: &Path, args: &[&str]) -> Result<ProbeOutput, String> {
            let key = format!("{} {}", exe.file_name().unwrap().to_string_lossy(), args.join(" "));
            self.answers.get(&key).cloned().unwrap_or_else(|| Err(format!("unexpected probe: {key}")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("2.1.328 (Claude Code)").as_deref(), Some("2.1.328"));
        assert_eq!(parse_version("codex-cli 0.170.0\n").as_deref(), Some("0.170.0"));
        assert_eq!(parse_version("1.5.11").as_deref(), Some("1.5.11"));
        assert_eq!(parse_version("v0.3.1-beta").as_deref(), Some("0.3.1-beta"));
        assert_eq!(parse_version("command not found"), None);
    }

    #[cfg(unix)]
    #[test]
    fn candidates_cover_path_and_install_places() {
        let c = candidates("agy", Some(OsStr::new("/a:/b")), Some(Path::new("/h")));
        assert_eq!(c[0], PathBuf::from("/a/agy"));
        assert!(c.contains(&PathBuf::from("/h/.local/bin/agy")));
        assert!(c.contains(&PathBuf::from("/usr/bin/agy")));
        assert!(candidates("claude", None, Some(Path::new("/h"))).contains(&PathBuf::from("/h/.claude/local/claude")));
    }

    #[cfg(unix)]
    #[test]
    fn system_probe_runs_without_a_shell_and_times_out() {
        let p = SystemProbe { timeout: Duration::from_millis(300) };
        let o = p.run(Path::new("/bin/echo"), &["1.2.3", "$(whoami)"]).unwrap();
        assert!(o.ok);
        assert_eq!(o.stdout.trim(), "1.2.3 $(whoami)", "arguments are not interpreted by a shell");
        assert!(p.run(Path::new("/bin/sleep"), &["5"]).unwrap_err().contains("did not answer"));
        assert!(p.run(Path::new("/nonexistent/x"), &[]).is_err());
    }
}
