//! Board Manager and Library Manager (§3.9.1) over `arduino-cli --json`.
//! Parsers are tested against output recorded from arduino-cli 1.5.1.

use crate::{parse_json, s, ArduinoCli, ArduinoError};
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Platform {
    pub id: String,
    pub name: String,
    pub maintainer: String,
    pub installed: Option<String>,
    pub latest: Option<String>,
    pub boards: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Library {
    pub name: String,
    pub author: String,
    pub sentence: String,
    pub category: String,
    pub latest: Option<String>,
    pub installed: Option<String>,
    pub website: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Board {
    pub name: String,
    pub fqbn: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BoardOption {
    pub option: String,
    pub label: String,
    pub values: Vec<(String, String, bool)>,
}

fn opt(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).filter(|x| !x.is_empty()).map(str::to_owned)
}

/// Fail when arduino-cli answered with `{"error": ...}`.
fn check(v: &Value) -> Result<(), ArduinoError> {
    match v.get("error").and_then(Value::as_str) {
        Some(e) => Err(ArduinoError::Failed(e.to_owned())),
        None => Ok(()),
    }
}

/// `core search --json` and `core list --json`.
pub fn parse_platforms(text: &str) -> Result<Vec<Platform>, ArduinoError> {
    let v = parse_json(text)?;
    check(&v)?;
    let arr = v.get("platforms").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok(arr
        .iter()
        .map(|p| {
            let latest = opt(p, "latest_version");
            let installed = opt(p, "installed_version");
            let rel = latest.as_ref().or(installed.as_ref()).and_then(|ver| p.get("releases").and_then(|r| r.get(ver)));
            Platform {
                id: s(p, "id"),
                name: rel.map(|r| s(r, "name")).unwrap_or_default(),
                maintainer: s(p, "maintainer"),
                installed,
                latest,
                boards: rel.and_then(|r| r.get("boards")).and_then(Value::as_array).into_iter().flatten().map(|b| s(b, "name")).collect(),
            }
        })
        .collect())
}

/// `lib search --json`. `installed` is filled from `lib list`.
pub fn parse_lib_search(text: &str) -> Result<Vec<Library>, ArduinoError> {
    let v = parse_json(text)?;
    check(&v)?;
    let arr = v.get("libraries").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok(arr
        .iter()
        .map(|l| {
            let latest = l.get("latest").cloned().unwrap_or(Value::Null);
            Library {
                name: s(l, "name"),
                author: s(&latest, "author"),
                sentence: s(&latest, "sentence"),
                category: s(&latest, "category"),
                latest: opt(&latest, "version"),
                installed: None,
                website: s(&latest, "website"),
            }
        })
        .collect())
}

/// `lib list --json`.
pub fn parse_lib_list(text: &str) -> Result<Vec<Library>, ArduinoError> {
    let v = parse_json(text)?;
    check(&v)?;
    let arr = v.get("installed_libraries").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok(arr
        .iter()
        .map(|e| {
            let l = e.get("library").unwrap_or(e);
            Library {
                name: s(l, "name"),
                author: s(l, "author"),
                sentence: s(l, "sentence"),
                category: s(l, "category"),
                latest: e.get("release").and_then(|r| opt(r, "version")),
                installed: opt(l, "version"),
                website: s(l, "website"),
            }
        })
        .collect())
}

/// `board listall --json`.
pub fn parse_boards(text: &str) -> Result<Vec<Board>, ArduinoError> {
    let v = parse_json(text)?;
    check(&v)?;
    let mut out: Vec<Board> = v.get("boards").and_then(Value::as_array).into_iter().flatten().map(|b| Board { name: s(b, "name"), fqbn: s(b, "fqbn") }).filter(|b| !b.fqbn.is_empty()).collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// `board details -b <fqbn> --json` -> menu options (cpu, flash size, ...).
pub fn parse_board_options(text: &str) -> Result<Vec<BoardOption>, ArduinoError> {
    let v = parse_json(text)?;
    check(&v)?;
    Ok(v.get("config_options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|o| BoardOption {
            option: s(o, "option"),
            label: s(o, "option_label"),
            values: o.get("values").and_then(Value::as_array).into_iter().flatten().map(|x| (s(x, "value"), s(x, "value_label"), x.get("selected").and_then(Value::as_bool).unwrap_or(false))).collect(),
        })
        .collect())
}

/// Names that are safe to pass to arduino-cli as one argument.
fn arg_ok(x: &str) -> Result<(), ArduinoError> {
    if x.is_empty() || x.len() > 200 || x.starts_with('-') || x.contains(['\n', '\0']) {
        return Err(ArduinoError::Failed(format!("'{x}' is not a valid name")));
    }
    Ok(())
}

impl ArduinoCli {
    pub fn update_index(&self) -> Result<(), ArduinoError> {
        check(&parse_json(&self.run(&["core", "update-index"])?)?)?;
        check(&parse_json(&self.run(&["lib", "update-index"])?)?)
    }

    pub fn core_search(&self, query: &str) -> Result<Vec<Platform>, ArduinoError> {
        let mut args = vec!["core", "search"];
        if !query.trim().is_empty() {
            arg_ok(query.trim())?;
            args.push(query.trim());
        }
        parse_platforms(&self.run(&args)?)
    }

    pub fn core_list(&self) -> Result<Vec<Platform>, ArduinoError> {
        parse_platforms(&self.run(&["core", "list"])?)
    }

    /// `id` is `vendor:arch` or `vendor:arch@version`.
    pub fn core_install(&self, id: &str) -> Result<(), ArduinoError> {
        arg_ok(id)?;
        check(&parse_json(&self.run(&["core", "install", id])?)?)
    }

    pub fn core_uninstall(&self, id: &str) -> Result<(), ArduinoError> {
        arg_ok(id)?;
        check(&parse_json(&self.run(&["core", "uninstall", id])?)?)
    }

    pub fn lib_search(&self, query: &str) -> Result<Vec<Library>, ArduinoError> {
        arg_ok(query.trim())?;
        let installed = self.lib_list().unwrap_or_default();
        let mut found = parse_lib_search(&self.run(&["lib", "search", query.trim(), "--omit-releases-details"])?)?;
        for l in &mut found {
            l.installed = installed.iter().find(|i| i.name == l.name).and_then(|i| i.installed.clone());
        }
        found.truncate(100);
        Ok(found)
    }

    pub fn lib_list(&self) -> Result<Vec<Library>, ArduinoError> {
        parse_lib_list(&self.run(&["lib", "list"])?)
    }

    /// `name` or `name@version`.
    pub fn lib_install(&self, name: &str) -> Result<(), ArduinoError> {
        arg_ok(name)?;
        check(&parse_json(&self.run(&["lib", "install", name])?)?)
    }

    pub fn lib_uninstall(&self, name: &str) -> Result<(), ArduinoError> {
        arg_ok(name)?;
        check(&parse_json(&self.run(&["lib", "uninstall", name])?)?)
    }

    pub fn board_listall(&self) -> Result<Vec<Board>, ArduinoError> {
        parse_boards(&self.run(&["board", "listall"])?)
    }

    pub fn board_options(&self, fqbn: &str) -> Result<Vec<BoardOption>, ArduinoError> {
        arg_ok(fqbn)?;
        parse_board_options(&self.run(&["board", "details", "-b", fqbn])?)
    }

    /// Write `compile_commands.json` for clangd without building
    /// (`compile --only-compilation-database`). Returns the build path that holds it.
    pub fn compile_database(&self, sketch: &std::path::Path, fqbn: &str, build_path: &std::path::Path) -> Result<std::path::PathBuf, ArduinoError> {
        arg_ok(fqbn)?;
        let r = crate::parse_build(&self.run(&["compile", "--only-compilation-database", "-b", fqbn, "--build-path", &build_path.to_string_lossy(), &sketch.to_string_lossy()])?)?;
        if !r.success {
            return Err(ArduinoError::Failed(r.error.unwrap_or_else(|| "could not generate the compilation database".into())));
        }
        let db = build_path.join("compile_commands.json");
        if db.is_file() {
            Ok(db)
        } else {
            Err(ArduinoError::Failed("arduino-cli did not write compile_commands.json".into()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platforms() {
        let t = r#"{"platforms":[{"id":"arduino:avr","maintainer":"Arduino","installed_version":"1.8.8","latest_version":"1.8.8",
          "releases":{"1.8.7":{"name":"old"},"1.8.8":{"name":"Arduino AVR Boards","boards":[{"name":"Arduino UNO"},{"name":"Arduino Nano"}]}}},
          {"id":"esp32:esp32","maintainer":"Espressif Systems","latest_version":"3.0.7","releases":{"3.0.7":{"name":"esp32","boards":[]}}}]}"#;
        let p = parse_platforms(t).unwrap();
        assert_eq!(p[0], Platform { id: "arduino:avr".into(), name: "Arduino AVR Boards".into(), maintainer: "Arduino".into(), installed: Some("1.8.8".into()), latest: Some("1.8.8".into()), boards: vec!["Arduino UNO".into(), "Arduino Nano".into()] });
        assert_eq!((p[1].installed.clone(), p[1].latest.clone()), (None, Some("3.0.7".into())));
        assert!(parse_platforms(r#"{"error":"Invalid argument passed: Platform 'x' not found"}"#).unwrap_err().to_string().contains("not found"));
        assert!(parse_platforms("{}").unwrap().is_empty());
    }

    #[test]
    fn libraries_and_boards() {
        let s = r#"{"libraries":[{"name":"ArduinoJson","latest":{"author":"Benoit Blanchon","version":"7.4.3","sentence":"A simple and efficient JSON library","category":"Data Processing","website":"https://arduinojson.org"},"available_versions":["7.4.3"]}]}"#;
        let l = parse_lib_search(s).unwrap();
        assert_eq!((l[0].name.as_str(), l[0].latest.as_deref(), l[0].category.as_str()), ("ArduinoJson", Some("7.4.3"), "Data Processing"));
        let i = r#"{"installed_libraries":[{"library":{"name":"Keypad","version":"3.1.1","author":"Mark Stanley","location":"user"}}]}"#;
        assert_eq!(parse_lib_list(i).unwrap()[0].installed.as_deref(), Some("3.1.1"));
        let b = r#"{"boards":[{"name":"Arduino Yún","fqbn":"arduino:avr:yun"},{"name":"Arduino Nano","fqbn":"arduino:avr:nano"},{"name":"no fqbn"}]}"#;
        assert_eq!(parse_boards(b).unwrap().iter().map(|x| x.fqbn.as_str()).collect::<Vec<_>>(), vec!["arduino:avr:nano", "arduino:avr:yun"]);
        let d = r#"{"config_options":[{"option":"cpu","option_label":"Processor","values":[{"value":"atmega328","value_label":"ATmega328P","selected":true},{"value":"atmega168","value_label":"ATmega168"}]}]}"#;
        let o = parse_board_options(d).unwrap();
        assert_eq!(o[0].values[0], ("atmega328".into(), "ATmega328P".into(), true));
    }

    #[test]
    fn rejects_flag_like_names() {
        let cli = ArduinoCli { program: "/nonexistent".into() };
        assert!(cli.lib_install("--git-url=x").is_err());
        assert!(cli.core_install("").is_err());
    }

    /// Against the real arduino-cli on this machine (read-only commands).
    #[test]
    #[ignore = "needs arduino-cli"]
    fn live_read_only() {
        let cli = ArduinoCli::discover(None).unwrap();
        assert!(cli.core_list().unwrap().iter().any(|p| p.id == "arduino:avr"));
        assert!(cli.board_listall().unwrap().iter().any(|b| b.fqbn == "arduino:avr:uno"));
        assert!(!cli.board_options("arduino:avr:nano").unwrap().is_empty());
        assert!(cli.lib_search("ArduinoJson").unwrap().iter().any(|l| l.name == "ArduinoJson"));
        let d = tempfile::tempdir().unwrap();
        let sk = d.path().join("s");
        std::fs::create_dir_all(&sk).unwrap();
        std::fs::write(sk.join("s.ino"), "void setup(){}\nvoid loop(){}\n").unwrap();
        let db = cli.compile_database(&sk, "arduino:avr:uno", &d.path().join("build")).unwrap();
        assert!(std::fs::read_to_string(db).unwrap().contains("s.ino.cpp"));
    }
}
