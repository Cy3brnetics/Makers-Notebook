//! PlatformIO projects: find `platformio.ini` and read its environments.

use serde::Serialize;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PioEnv {
    pub name: String,
    pub platform: Option<String>,
    pub board: Option<String>,
    pub framework: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PioProject {
    pub ini: String,
    pub default_envs: Vec<String>,
    pub envs: Vec<PioEnv>,
}

/// Parse the INI text (sections, `key = value`, `;`/`#` comments, indented continuation lines).
pub fn parse_ini(ini_path: &str, text: &str) -> PioProject {
    let mut p = PioProject { ini: ini_path.into(), default_envs: vec![], envs: vec![] };
    let mut section = String::new();
    let mut last_key = String::new();
    for raw in text.lines() {
        let line = raw.split([';', '#']).next().unwrap_or("");
        if line.trim().is_empty() {
            continue;
        }
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            section = t[1..t.len() - 1].trim().to_string();
            if let Some(name) = section.strip_prefix("env:") {
                p.envs.push(PioEnv { name: name.trim().into(), platform: None, board: None, framework: None });
            }
            continue;
        }
        let (key, val) = if raw.starts_with([' ', '\t']) && !t.contains('=') {
            (last_key.clone(), t.to_string())
        } else if let Some((k, v)) = t.split_once('=') {
            last_key = k.trim().to_string();
            (last_key.clone(), v.trim().to_string())
        } else {
            continue;
        };
        if section == "platformio" && key == "default_envs" {
            p.default_envs.extend(val.split([',', ' ']).filter(|x| !x.is_empty()).map(str::to_string));
        } else if section.starts_with("env:") {
            if let Some(e) = p.envs.last_mut() {
                match key.as_str() {
                    "platform" => e.platform = Some(val),
                    "board" => e.board = Some(val),
                    "framework" => e.framework = Some(val),
                    _ => {}
                }
            }
        }
    }
    p
}

/// `platformio.ini` at the project root (or `custom` path).
pub fn detect(root: &Path, custom: Option<&str>) -> Option<PioProject> {
    let rel = custom.unwrap_or("platformio.ini");
    let text = std::fs::read_to_string(root.join(rel)).ok()?;
    Some(parse_ini(rel, &text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_environments() {
        let ini = "; PlatformIO Project Configuration File\n[platformio]\ndefault_envs = featheresp32s3\n\n[env]\nmonitor_speed = 115200\n\n[env:featheresp32s3]\nplatform = espressif32\nboard = adafruit_feather_esp32s3 ; inline comment\nframework = arduino\nlib_deps =\n    bblanchon/ArduinoJson@^7\n\n[env:pico]\nplatform = raspberrypi\nboard = pico\n";
        let p = parse_ini("platformio.ini", ini);
        assert_eq!(p.default_envs, vec!["featheresp32s3"]);
        assert_eq!(p.envs.len(), 2);
        assert_eq!(p.envs[0], PioEnv { name: "featheresp32s3".into(), platform: Some("espressif32".into()), board: Some("adafruit_feather_esp32s3".into()), framework: Some("arduino".into()) });
        assert_eq!(p.envs[1].board.as_deref(), Some("pico"));
        let d = tempfile::tempdir().unwrap();
        assert!(detect(d.path(), None).is_none());
        std::fs::write(d.path().join("platformio.ini"), ini).unwrap();
        assert_eq!(detect(d.path(), None).unwrap().envs.len(), 2);
    }
}
