//! Arduino toolchain (Phase 5 core, v0.1): drives `arduino-cli --json`.
//!
//! Spec: `roadmap-detailed.md` §3.9. The gRPC daemon mode is a Phase 5
//! evaluation item (§2.5 R15) and is not used here.
//!
//! All parsing is separated from process spawning so it can be tested
//! against recorded JSON without a board or toolchain.

pub mod manage;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, thiserror::Error)]
pub enum ArduinoError {
    #[error("arduino-cli was not found on PATH")]
    NotInstalled,
    #[error("failed to run arduino-cli: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("arduino-cli returned output that is not JSON: {0}")]
    BadJson(String),
    #[error("arduino-cli failed: {0}")]
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Note,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub severity: Severity,
    pub message: String,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SectionSize {
    pub name: String,
    pub size: u64,
    pub max_size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BuildResult {
    pub success: bool,
    pub error: Option<String>,
    pub stdout: String,
    pub stderr: String,
    pub build_path: Option<String>,
    pub sizes: Vec<SectionSize>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BoardMatch {
    pub name: String,
    pub fqbn: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DetectedPort {
    pub address: String,
    pub label: String,
    pub protocol: String,
    pub boards: Vec<BoardMatch>,
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or_default().to_owned()
}

fn parse_json(text: &str) -> Result<Value, ArduinoError> {
    serde_json::from_str(text).map_err(|_| ArduinoError::BadJson(text.chars().take(500).collect()))
}

/// Parse `compile --json` or `upload --json` output.
pub fn parse_build(text: &str) -> Result<BuildResult, ArduinoError> {
    let v = parse_json(text)?;
    let br = v.get("builder_result").cloned().unwrap_or(Value::Null);
    let sizes = br
        .get("executable_sections_size")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|x| SectionSize {
                    name: s(x, "name"),
                    size: x.get("size").and_then(Value::as_u64).unwrap_or(0),
                    max_size: x.get("max_size").and_then(Value::as_u64).unwrap_or(0),
                })
                .collect()
        })
        .unwrap_or_default();
    let mut diagnostics = Vec::new();
    for d in br
        .get("diagnostics")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let sev = match s(d, "severity").to_ascii_lowercase().as_str() {
            "warning" => Severity::Warning,
            "note" | "info" => Severity::Note,
            _ => Severity::Error,
        };
        let push = |out: &mut Vec<Diagnostic>, d: &Value, severity| {
            out.push(Diagnostic {
                severity,
                // First line only; the rest is the compiler's caret excerpt.
                message: s(d, "message").lines().next().unwrap_or_default().to_owned(),
                file: d.get("file").and_then(Value::as_str).map(str::to_owned),
                line: d.get("line").and_then(Value::as_u64).map(|n| n as u32),
                column: d.get("column").and_then(Value::as_u64).map(|n| n as u32),
            })
        };
        push(&mut diagnostics, d, sev);
        for n in d.get("notes").and_then(Value::as_array).into_iter().flatten() {
            push(&mut diagnostics, n, Severity::Note);
        }
    }
    let success = v
        .get("success")
        .and_then(Value::as_bool)
        // Older CLIs omit `success` on a clean build.
        .unwrap_or_else(|| v.get("error").is_none());
    Ok(BuildResult {
        success,
        error: v.get("error").and_then(Value::as_str).map(str::to_owned),
        stdout: s(&v, "compiler_out"),
        stderr: s(&v, "compiler_err"),
        build_path: br.get("build_path").and_then(Value::as_str).map(str::to_owned),
        sizes,
        diagnostics,
    })
}

/// Parse `board list --json`.
pub fn parse_board_list(text: &str) -> Result<Vec<DetectedPort>, ArduinoError> {
    let v = parse_json(text)?;
    // 1.x: {"detected_ports":[...]}; 0.x: a bare array.
    let ports = v
        .get("detected_ports")
        .or(Some(&v))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Ok(ports
        .iter()
        .map(|p| {
            let port = p.get("port").unwrap_or(p);
            DetectedPort {
                address: s(port, "address"),
                label: s(port, "label"),
                protocol: s(port, "protocol"),
                boards: p
                    .get("matching_boards")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(|b| BoardMatch {
                        name: s(b, "name"),
                        fqbn: s(b, "fqbn"),
                    })
                    .collect(),
            }
        })
        .collect())
}

#[derive(Debug, Clone)]
pub struct ArduinoCli {
    pub program: PathBuf,
}

impl ArduinoCli {
    /// Find `arduino-cli` on PATH (or use an explicit path).
    pub fn discover(explicit: Option<&Path>) -> Result<Self, ArduinoError> {
        if let Some(p) = explicit {
            return if p.is_file() {
                Ok(Self { program: p.into() })
            } else {
                Err(ArduinoError::NotInstalled)
            };
        }
        let exe = if cfg!(windows) { "arduino-cli.exe" } else { "arduino-cli" };
        std::env::var_os("PATH")
            .and_then(|paths| {
                std::env::split_paths(&paths)
                    .map(|d| d.join(exe))
                    .find(|p| p.is_file())
            })
            .map(|program| Self { program })
            .ok_or(ArduinoError::NotInstalled)
    }

    fn run(&self, args: &[&str]) -> Result<String, ArduinoError> {
        let out = Command::new(&self.program).args(args).arg("--json").output()?;
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        if stdout.trim().is_empty() {
            return Err(ArduinoError::Failed(
                String::from_utf8_lossy(&out.stderr).trim().to_owned(),
            ));
        }
        Ok(stdout)
    }

    pub fn version(&self) -> Result<String, ArduinoError> {
        let v = parse_json(&self.run(&["version"])?)?;
        Ok(s(&v, "VersionString"))
    }

    pub fn board_list(&self) -> Result<Vec<DetectedPort>, ArduinoError> {
        parse_board_list(&self.run(&["board", "list"])?)
    }

    pub fn compile(&self, sketch: &Path, fqbn: &str) -> Result<BuildResult, ArduinoError> {
        parse_build(&self.run(&["compile", "-b", fqbn, &sketch.to_string_lossy()])?)
    }

    /// Compile the current source and upload it. Uses `compile --upload`,
    /// because plain `arduino-cli upload` flashes the last build, which is
    /// stale (or missing) if the sketch changed since. The caller must
    /// release the serial port first (see `mn-serial`'s handoff) or the
    /// upload fails with "port busy".
    pub fn upload(
        &self,
        sketch: &Path,
        fqbn: &str,
        port: &str,
    ) -> Result<BuildResult, ArduinoError> {
        parse_build(&self.run(&["compile", "--upload", "-b", fqbn, "-p", port, &sketch.to_string_lossy()])?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &str = r#"{"compiler_out":"Sketch uses 2256 bytes (6%)\n","compiler_err":"",
      "builder_result":{"build_path":"/tmp/b","executable_sections_size":[
        {"name":"text","size":2256,"max_size":32256},{"name":"data","size":188,"max_size":2048}]},
      "upload_result":{},"success":true}"#;

    // Recorded from arduino-cli 1.5.1 compiling `void setup(){ oops }`.
    const FAIL: &str = r#"{"compiler_out":"","compiler_err":"mnblink.ino:1:15: error: 'oops' was not declared in this scope\n",
      "builder_result":{"build_path":"/tmp/b","diagnostics":[{"severity":"ERROR",
        "message":"'oops' was not declared in this scope\n void setup(){ oops }\n               ^~~~",
        "file":"/tmp/mnblink/mnblink.ino","line":1,"column":15,
        "context":[{"message":"In function 'void setup()':","file":"/tmp/mnblink/mnblink.ino"}],
        "notes":[{"message":"suggested alternative: 'loop'\n ...","file":"/tmp/mnblink/mnblink.ino","line":1,"column":15}]}]},
      "upload_result":{},"success":false,"error":"Error during build: exit status 1"}"#;

    #[test]
    fn parses_successful_build() {
        let r = parse_build(OK).unwrap();
        assert!(r.success);
        assert_eq!(r.sizes[0].size, 2256);
        assert_eq!(r.sizes[1].max_size, 2048);
        assert!(r.diagnostics.is_empty());
    }

    #[test]
    fn parses_failed_build_diagnostics() {
        let r = parse_build(FAIL).unwrap();
        assert!(!r.success);
        assert_eq!(r.error.as_deref(), Some("Error during build: exit status 1"));
        assert_eq!(r.diagnostics.len(), 2);
        let d = &r.diagnostics[0];
        assert_eq!(d.severity, Severity::Error);
        assert_eq!(d.message, "'oops' was not declared in this scope");
        assert_eq!((d.line, d.column), (Some(1), Some(15)));
        assert_eq!(r.diagnostics[1].severity, Severity::Note);
    }

    #[test]
    fn parses_board_list_with_matches() {
        let j = r#"{"detected_ports":[
          {"port":{"address":"/dev/ttyS0","label":"/dev/ttyS0","protocol":"serial"}},
          {"matching_boards":[{"name":"Arduino Uno","fqbn":"arduino:avr:uno"}],
           "port":{"address":"/dev/ttyACM0","label":"/dev/ttyACM0","protocol":"serial"}}]}"#;
        let ports = parse_board_list(j).unwrap();
        assert_eq!(ports.len(), 2);
        assert!(ports[0].boards.is_empty());
        assert_eq!(ports[1].boards[0].fqbn, "arduino:avr:uno");
    }

    #[test]
    fn rejects_non_json() {
        assert!(matches!(parse_build("boom"), Err(ArduinoError::BadJson(_))));
    }

    /// Runs the real `arduino-cli` against a throwaway sketch. Needs the
    /// `arduino:avr` core installed, so it is ignored by default:
    /// `cargo test -p mn-arduino -- --ignored`
    #[test]
    #[ignore = "needs arduino-cli and the arduino:avr core"]
    fn live_compile_good_and_bad_sketch() {
        let cli = ArduinoCli::discover(None).expect("arduino-cli on PATH");
        assert!(!cli.version().unwrap().is_empty());
        let dir = std::env::temp_dir().join(format!("mn-arduino-live-{}", std::process::id()));
        let sketch = dir.join("live");
        std::fs::create_dir_all(&sketch).unwrap();
        let ino = sketch.join("live.ino");

        std::fs::write(&ino, "void setup(){pinMode(13,OUTPUT);}\nvoid loop(){digitalWrite(13,HIGH);}\n").unwrap();
        let ok = cli.compile(&sketch, "arduino:avr:uno").unwrap();
        assert!(ok.success, "{ok:?}");
        assert_eq!(ok.sizes[0].name, "text");
        assert!(ok.sizes[0].size > 0 && ok.sizes[0].size < ok.sizes[0].max_size);

        std::fs::write(&ino, "void setup(){ oops }\nvoid loop(){}\n").unwrap();
        let bad = cli.compile(&sketch, "arduino:avr:uno").unwrap();
        assert!(!bad.success);
        let d = bad.diagnostics.iter().find(|d| d.severity == Severity::Error).expect("an error diagnostic");
        assert_eq!((d.line, d.column), (Some(1), Some(15)));
        assert!(d.message.contains("oops"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
