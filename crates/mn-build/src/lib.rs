//! Phase 5 build backends (spec `roadmap-detailed.md` §3.9.3, §3.20.3).
//!
//! A backend turns the project's `build` config into a [`Plan`] of commands
//! (no shell unless the user wrote a custom script), runs them with
//! [`run`], streaming output lines, and parses compiler diagnostics from the
//! output. Commands named in a project's config only run when the user
//! presses Verify or Upload, never when a project is opened.

pub mod diag;
pub mod pio;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub use diag::{Diagnostic, Severity};

#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    #[error("{0}")]
    Config(String),
    #[error("{0} was not found on PATH")]
    NotInstalled(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Verify,
    Upload,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Step {
    pub program: String,
    pub args: Vec<String>,
    /// Project-relative working directory.
    pub cwd: String,
    pub env: BTreeMap<String, String>,
}

impl Step {
    fn new(program: &str, args: &[&str]) -> Self {
        Step { program: program.into(), args: args.iter().map(|s| s.to_string()).collect(), cwd: ".".into(), env: BTreeMap::new() }
    }

    /// How the step reads in the UI.
    pub fn display(&self) -> String {
        let q = |a: &String| if a.contains(' ') { format!("\"{a}\"") } else { a.clone() };
        std::iter::once(&self.program).chain(self.args.iter()).map(q).collect::<Vec<_>>().join(" ")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Plan {
    pub steps: Vec<Step>,
    /// User regex for `custom_script` (named groups `file`, `line`, `col`, `severity`, `message`).
    pub error_regex: Option<String>,
    /// `cargo --message-format=json` output.
    pub cargo_json: bool,
}

fn get<'a>(extra: &'a BTreeMap<String, Value>, k: &str) -> Option<&'a str> {
    extra.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn list(extra: &BTreeMap<String, Value>, k: &str) -> Vec<String> {
    match extra.get(k) {
        Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
        Some(Value::String(s)) => s.split([',', ' ']).filter(|x| !x.is_empty()).map(str::to_string).collect(),
        _ => vec![],
    }
}

fn shell(cmd: &str) -> Step {
    if cfg!(windows) {
        Step::new("cmd", &["/C", cmd])
    } else {
        Step::new("sh", &["-c", cmd])
    }
}

fn rel_ok(p: &str) -> Result<(), BuildError> {
    if Path::new(p).is_absolute() || p.split(['/', '\\']).any(|s| s == "..") {
        return Err(BuildError::Config(format!("'{p}' must be a path inside the project")));
    }
    Ok(())
}

/// Build the command plan for a toolchain (`platformio`, `cmake`, `make`, `cargo`, `custom_script`).
/// `extra` is the `build` section of `.maker/config.json`; `port` is the serial port for uploads.
pub fn plan(toolchain: &str, extra: &BTreeMap<String, Value>, action: Action, port: Option<&str>) -> Result<Plan, BuildError> {
    let mut p = Plan { steps: vec![], error_regex: None, cargo_json: false };
    match toolchain {
        "platformio" => {
            let mut args = vec!["run".to_string()];
            if let Some(env) = get(extra, "environment") {
                args.extend(["-e".into(), env.trim_start_matches("env:").to_string()]);
            }
            if let Some(ini) = get(extra, "custom_ini_path") {
                rel_ok(ini)?;
                args.extend(["-c".into(), ini.to_string()]);
            }
            if action == Action::Upload {
                args.extend(["-t".into(), "upload".into()]);
                if let Some(port) = port {
                    args.extend(["--upload-port".into(), port.to_string()]);
                }
            }
            p.steps.push(Step { program: "pio".into(), args, cwd: ".".into(), env: BTreeMap::new() });
        }
        "cmake" => {
            let dir = get(extra, "build_dir").unwrap_or("build");
            rel_ok(dir)?;
            let mut cfg = vec!["-S".to_string(), ".".into(), "-B".into(), dir.into(), "-DCMAKE_EXPORT_COMPILE_COMMANDS=ON".into()];
            if let Some(g) = get(extra, "generator") {
                cfg.extend(["-G".into(), g.into()]);
            }
            if let Some(t) = get(extra, "build_type") {
                cfg.push(format!("-DCMAKE_BUILD_TYPE={t}"));
            }
            if let Some(tf) = get(extra, "toolchain_file") {
                rel_ok(tf)?;
                cfg.push(format!("-DCMAKE_TOOLCHAIN_FILE={tf}"));
            }
            let mut env = BTreeMap::new();
            for k in ["CC", "CXX", "AS", "LD"] {
                if let Some(v) = get(extra, &k.to_lowercase()).or(get(extra, k)) {
                    env.insert(k.to_string(), v.to_string());
                }
            }
            p.steps.push(Step { program: "cmake".into(), args: cfg, cwd: ".".into(), env: env.clone() });
            let mut b = vec!["--build".to_string(), dir.into()];
            if action == Action::Upload {
                b.extend(["--target".into(), get(extra, "flash_target").unwrap_or("flash").into()]);
            }
            p.steps.push(Step { program: "cmake".into(), args: b, cwd: ".".into(), env });
        }
        "make" => {
            let mut args: Vec<String> = vec![];
            if let Some(dir) = get(extra, "make_dir") {
                rel_ok(dir)?;
                args.extend(["-C".into(), dir.into()]);
            }
            match action {
                Action::Verify => args.extend(get(extra, "target").map(str::to_string)),
                Action::Upload => args.push(get(extra, "flash_target").unwrap_or("flash").into()),
            }
            p.steps.push(Step { program: "make".into(), args, cwd: ".".into(), env: BTreeMap::new() });
        }
        "cargo" => {
            let mut args = vec![if action == Action::Upload && get(extra, "runner").is_none() { "run" } else { "build" }.to_string(), "--message-format=json-diagnostic-rendered-ansi".into()];
            if let Some(t) = get(extra, "target") {
                args.extend(["--target".into(), t.into()]);
            }
            let feats = list(extra, "features");
            if !feats.is_empty() {
                args.extend(["--features".into(), feats.join(",")]);
            }
            if get(extra, "build_type") == Some("release") {
                args.push("--release".into());
            }
            p.cargo_json = true;
            p.steps.push(Step { program: "cargo".into(), args, cwd: ".".into(), env: BTreeMap::new() });
            if action == Action::Upload {
                if let Some(runner) = get(extra, "runner") {
                    p.steps.push(shell(runner));
                }
            }
        }
        "custom_script" => {
            let key = if action == Action::Upload { "custom_flash_command" } else { "custom_build_command" };
            let cmd = get(extra, key).ok_or_else(|| BuildError::Config(format!("set build.{key} in .maker/config.json")))?;
            let cmd = cmd.replace("{port}", port.unwrap_or(""));
            p.steps.push(shell(&cmd));
            if let Some(re) = get(extra, "error_regex") {
                regex::Regex::new(re).map_err(|e| BuildError::Config(format!("build.error_regex: {e}")))?;
                p.error_regex = Some(re.into());
            }
        }
        other => return Err(BuildError::Config(format!("toolchain '{other}' is not available yet"))),
    }
    Ok(p)
}

pub fn which(program: &str) -> Option<PathBuf> {
    if program.contains('/') || program.contains('\\') {
        return Path::new(program).is_file().then(|| program.into());
    }
    let exts: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat", ""] } else { &[""] };
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).flat_map(|d| exts.iter().map(move |e| d.join(format!("{program}{e}")))).find(|p| p.is_file())
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Outcome {
    pub success: bool,
    /// The step that failed, as typed.
    pub failed_step: Option<String>,
    pub output: String,
    pub diagnostics: Vec<Diagnostic>,
}

const MAX_OUTPUT: usize = 2 * 1024 * 1024;

/// Run every step in `root`, stopping at the first failure. `line` receives
/// output lines as they arrive (stdout and stderr interleaved per line).
pub fn run(root: &Path, plan: &Plan, line: &(dyn Fn(&str) + Send + Sync)) -> Result<Outcome, BuildError> {
    let mut output = String::new();
    for step in &plan.steps {
        if which(&step.program).is_none() {
            return Err(BuildError::NotInstalled(step.program.clone()));
        }
        line(&format!("$ {}", step.display()));
        output.push_str(&format!("$ {}\n", step.display()));
        let mut child = Command::new(&step.program).args(&step.args).current_dir(root.join(&step.cwd)).envs(&step.env).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let mut readers = Vec::new();
        for stream in [child.stdout.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>), child.stderr.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>)].into_iter().flatten() {
            let tx = tx.clone();
            readers.push(std::thread::spawn(move || {
                for l in BufReader::new(stream).lines().map_while(Result::ok) {
                    if tx.send(l).is_err() {
                        break;
                    }
                }
            }));
        }
        drop(tx);
        for l in rx {
            let shown = if plan.cargo_json { diag::cargo_rendered(&l) } else { Some(l.clone()) };
            if let Some(s) = shown {
                line(&s);
            }
            if output.len() < MAX_OUTPUT {
                output.push_str(&l);
                output.push('\n');
            }
        }
        for r in readers {
            let _ = r.join();
        }
        let status = child.wait()?;
        if !status.success() {
            let diagnostics = diag::parse(&output, plan, root);
            return Ok(Outcome { success: false, failed_step: Some(step.display()), output, diagnostics });
        }
    }
    let diagnostics = diag::parse(&output, plan, root);
    Ok(Outcome { success: true, failed_step: None, output, diagnostics })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn extra(v: Value) -> BTreeMap<String, Value> {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn plans() {
        let p = plan("platformio", &extra(json!({"environment":"env:featheresp32s3"})), Action::Upload, Some("/dev/ttyACM0")).unwrap();
        assert_eq!(p.steps[0].display(), "pio run -e featheresp32s3 -t upload --upload-port /dev/ttyACM0");
        let p = plan("cmake", &extra(json!({"generator":"Unix Makefiles","build_type":"Release","toolchain_file":"cmake/arm.cmake","cc":"arm-none-eabi-gcc"})), Action::Verify, None).unwrap();
        assert_eq!(p.steps[0].display(), "cmake -S . -B build -DCMAKE_EXPORT_COMPILE_COMMANDS=ON -G \"Unix Makefiles\" -DCMAKE_BUILD_TYPE=Release -DCMAKE_TOOLCHAIN_FILE=cmake/arm.cmake");
        assert_eq!(p.steps[0].env.get("CC").map(String::as_str), Some("arm-none-eabi-gcc"));
        assert_eq!(p.steps[1].display(), "cmake --build build");
        assert!(plan("cmake", &extra(json!({"build_dir":"../out"})), Action::Verify, None).is_err());
        let p = plan("cargo", &extra(json!({"target":"thumbv7em-none-eabihf","features":["defmt"],"runner":"probe-rs run --chip STM32F401CCUx target/x"})), Action::Upload, None).unwrap();
        assert_eq!(p.steps[0].display(), "cargo build --message-format=json-diagnostic-rendered-ansi --target thumbv7em-none-eabihf --features defmt");
        assert!(p.cargo_json && p.steps[1].args.last().unwrap().starts_with("probe-rs"));
        let p = plan("make", &extra(json!({"flash_target":"upload"})), Action::Upload, None).unwrap();
        assert_eq!(p.steps[0].display(), "make upload");
        let p = plan("custom_script", &extra(json!({"custom_flash_command":"./flash.sh {port}","error_regex":"^(?P<file>[^:]+):(?P<line>\\d+): (?P<message>.*)$"})), Action::Upload, Some("COM3")).unwrap();
        assert!(p.steps[0].args.last().unwrap().ends_with("./flash.sh COM3"));
        assert!(plan("custom_script", &extra(json!({})), Action::Verify, None).unwrap_err().to_string().contains("custom_build_command"));
        assert!(plan("custom_script", &extra(json!({"custom_build_command":"x","error_regex":"("})), Action::Verify, None).is_err());
        assert!(plan("zephyr", &extra(json!({})), Action::Verify, None).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn runs_steps_streams_and_stops_at_failure() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("main.c"), "int main(){}\n").unwrap();
        let p = plan("custom_script", &extra(json!({"custom_build_command":"echo building; echo 'main.c:1:5: error: expected ; before }' >&2; exit 2"})), Action::Verify, None).unwrap();
        let seen = std::sync::Mutex::new(Vec::new());
        let o = run(d.path(), &p, &|l| seen.lock().unwrap().push(l.to_string())).unwrap();
        assert!(!o.success && o.failed_step.is_some());
        assert!(seen.lock().unwrap().iter().any(|l| l == "building"));
        assert_eq!(o.diagnostics.len(), 1);
        assert_eq!((o.diagnostics[0].file.as_deref(), o.diagnostics[0].line, o.diagnostics[0].column), (Some("main.c"), Some(1), Some(5)));
        let ok = plan("custom_script", &extra(json!({"custom_build_command":"true"})), Action::Verify, None).unwrap();
        assert!(run(d.path(), &ok, &|_| {}).unwrap().success);
        let missing = Plan { steps: vec![Step::new("definitely-not-a-tool-xyz", &[])], error_regex: None, cargo_json: false };
        assert!(matches!(run(d.path(), &missing, &|_| {}), Err(BuildError::NotInstalled(_))));
    }
}
