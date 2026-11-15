//! Config Engine (Phase 1, v0.1 cut): one-level `.maker/config.json`.
//!
//! Spec: `roadmap-detailed.md` §3.20 and §4.2.2.
//!
//! v0.1 scope:
//! - Load `.maker/config.json` (or root `maker.config.json`), overlay the
//!   untracked `.maker/config.local.json`, and validate the result.
//! - `schema_version` migrations run on load. Files written by a newer
//!   version are rejected instead of being silently downgraded.
//! - Sections owned by later phases (`ai`, `cad`, ...) are kept verbatim in
//!   `extra` so a round-trip never deletes them, but nothing reads them yet.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// The schema version this build reads and writes.
pub const CURRENT_SCHEMA_VERSION: u64 = 1;

pub const CONFIG_DIR: &str = ".maker";
pub const CONFIG_FILE: &str = "config.json";
pub const LOCAL_CONFIG_FILE: &str = "config.local.json";
pub const ROOT_CONFIG_FILE: &str = "maker.config.json";

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("I/O error on {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid JSON in {path}: {source}")]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("config must be a JSON object ({path})")]
    NotAnObject { path: PathBuf },
    #[error(
        "config schema_version {found} is newer than this build supports ({supported}); update Maker's Notebook"
    )]
    TooNew { found: u64, supported: u64 },
    #[error("config failed validation: {0:?}")]
    Invalid(Vec<ValidationIssue>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ValidationIssue {
    pub field: String,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Toolchain {
    /// Pure CAD, documentation or notebook project. Compile/upload UI is hidden.
    #[default]
    None,
    /// Arduino through `arduino-cli --json` (v0.1).
    ArduinoCli,
    /// PlatformIO (`pio run`), Phase 5.
    Platformio,
    /// CMake configure + build, Phase 5.
    Cmake,
    /// GNU Make, Phase 5.
    Make,
    /// Cargo (Rust embedded), Phase 5.
    Cargo,
    /// `build.custom_build_command` / `custom_flash_command`, Phase 5.
    #[serde(rename = "custom_script", alias = "custom-script")]
    CustomScript,
    /// A toolchain this build does not know. Accepted, but builds report it as "not available yet".
    #[serde(other)]
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BuildConfig {
    pub enabled: bool,
    pub toolchain: Toolchain,
    /// Fully qualified board name, e.g. `arduino:avr:uno`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fqbn: Option<String>,
    /// Sketch directory relative to the project root.
    pub sketch: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Default for BuildConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            toolchain: Toolchain::None,
            fqbn: None,
            sketch: ".".into(),
            extra: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LineEnding {
    #[default]
    Lf,
    Crlf,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SerialConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    pub baud: u32,
    pub line_ending: LineEnding,
    /// Release the monitor before upload and reconnect after (§3.9 smart handoff).
    pub auto_handoff: bool,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Default for SerialConfig {
    fn default() -> Self {
        Self {
            port: None,
            baud: 115_200,
            line_ending: LineEnding::Lf,
            auto_handoff: true,
            extra: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectConfig {
    pub schema_version: u64,
    pub project_name: String,
    pub version: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    pub virtual_desktop: u8,
    pub build: BuildConfig,
    pub serial: SerialConfig,
    /// Later-phase sections (`ai`, `cad`, `inventory`, ...), preserved verbatim.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Default for ProjectConfig {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            project_name: String::new(),
            version: "0.1.0".into(),
            description: String::new(),
            tags: Vec::new(),
            virtual_desktop: 1,
            build: BuildConfig::default(),
            serial: SerialConfig::default(),
            extra: BTreeMap::new(),
        }
    }
}

const ALLOWED_BAUD: &[u32] = &[
    300, 1200, 2400, 4800, 9600, 14400, 19200, 28800, 38400, 57600, 74880, 115200, 230400, 250000,
    460800, 500000, 921600, 1000000, 2000000,
];

impl ProjectConfig {
    pub fn named(name: impl Into<String>) -> Self {
        Self {
            project_name: name.into(),
            ..Self::default()
        }
    }

    pub fn validate(&self) -> Vec<ValidationIssue> {
        let mut issues = Vec::new();
        let mut push = |field: &str, message: String| {
            issues.push(ValidationIssue {
                field: field.into(),
                message,
            })
        };
        if self.project_name.trim().is_empty() {
            push("project_name", "must not be empty".into());
        }
        if !(1..=9).contains(&self.virtual_desktop) {
            push(
                "virtual_desktop",
                format!("must be 1..=9, got {}", self.virtual_desktop),
            );
        }
        if !ALLOWED_BAUD.contains(&self.serial.baud) {
            push(
                "serial.baud",
                format!("unsupported baud rate {}", self.serial.baud),
            );
        }
        if self.build.enabled && self.build.toolchain == Toolchain::ArduinoCli {
            match &self.build.fqbn {
                None => push("build.fqbn", "required when toolchain is arduino-cli".into()),
                Some(f) if f.split(':').count() < 3 || f.split(':').any(str::is_empty) => push(
                    "build.fqbn",
                    format!("expected vendor:arch:board, got {f:?}"),
                ),
                _ => {}
            }
        }
        if Path::new(&self.build.sketch).is_absolute() || self.build.sketch.contains("..") {
            push(
                "build.sketch",
                "must be a relative path inside the project".into(),
            );
        }
        // §3.13.5: consumer subscriptions are never pooled. Reject a config that
        // tries to enable it, even though the AI section is not used in v0.1.
        if let Some(rot) = self
            .extra
            .get("ai")
            .and_then(|ai| ai.get("pool"))
            .and_then(|p| p.get("allow_subscription_rotation"))
        {
            if rot != &Value::Bool(false) {
                push(
                    "ai.pool.allow_subscription_rotation",
                    "must be false; consumer subscriptions are never pooled".into(),
                );
            }
        }
        issues
    }

    /// True when the toolbar should show compile/upload actions.
    pub fn build_actions_visible(&self) -> bool {
        self.build.enabled && !matches!(self.build.toolchain, Toolchain::None | Toolchain::Unsupported)
    }
}

/// Where a project's config was found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfigSources {
    pub primary: Option<PathBuf>,
    pub local: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LoadedConfig {
    pub config: ProjectConfig,
    pub sources: ConfigSources,
    /// Version the file was written with, before migration.
    pub migrated_from: Option<u64>,
}

fn read_object(path: &Path) -> Result<Map<String, Value>, ConfigError> {
    let text = fs::read_to_string(path).map_err(|source| ConfigError::Io {
        path: path.into(),
        source,
    })?;
    match serde_json::from_str::<Value>(&text).map_err(|source| ConfigError::Json {
        path: path.into(),
        source,
    })? {
        Value::Object(m) => Ok(m),
        _ => Err(ConfigError::NotAnObject { path: path.into() }),
    }
}

/// Deep merge: objects merge key by key, everything else is replaced by `overlay`.
pub fn merge(base: &mut Value, overlay: Value) {
    match (base, overlay) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o {
                merge(b.entry(k).or_insert(Value::Null), v);
            }
        }
        (slot, v) => *slot = v,
    }
}

/// Run migrations from `from` up to [`CURRENT_SCHEMA_VERSION`].
fn migrate(doc: &mut Map<String, Value>, from: u64) -> Result<(), ConfigError> {
    if from > CURRENT_SCHEMA_VERSION {
        return Err(ConfigError::TooNew {
            found: from,
            supported: CURRENT_SCHEMA_VERSION,
        });
    }
    let mut v = from;
    while v < CURRENT_SCHEMA_VERSION {
        match v {
            // v0: pre-release drafts used `name` instead of `project_name`.
            0 => {
                if !doc.contains_key("project_name") {
                    if let Some(name) = doc.remove("name") {
                        doc.insert("project_name".into(), name);
                    }
                }
            }
            _ => unreachable!("missing migration step from schema_version {v}"),
        }
        v += 1;
    }
    doc.insert("schema_version".into(), CURRENT_SCHEMA_VERSION.into());
    Ok(())
}

/// Locate the tracked config file for a project root.
pub fn find_primary(root: &Path) -> Option<PathBuf> {
    [
        root.join(CONFIG_DIR).join(CONFIG_FILE),
        root.join(ROOT_CONFIG_FILE),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

/// Load, merge, migrate and validate the config for `root`.
///
/// A project with no config file gets defaults, named after its directory.
pub fn load(root: &Path) -> Result<LoadedConfig, ConfigError> {
    let primary = find_primary(root);
    let local_path = root.join(CONFIG_DIR).join(LOCAL_CONFIG_FILE);
    let local = local_path.is_file().then_some(local_path);

    let mut doc = match &primary {
        Some(p) => read_object(p)?,
        None => Map::new(),
    };
    let from = doc
        .get("schema_version")
        .and_then(Value::as_u64)
        .unwrap_or(if primary.is_some() {
            0
        } else {
            CURRENT_SCHEMA_VERSION
        });
    migrate(&mut doc, from)?;

    let mut value = Value::Object(doc);
    if let Some(l) = &local {
        let mut overlay = read_object(l)?;
        // The local overlay may not change the schema version.
        overlay.remove("schema_version");
        merge(&mut value, Value::Object(overlay));
    }

    let mut config: ProjectConfig =
        serde_json::from_value(value).map_err(|source| ConfigError::Json {
            path: primary.clone().unwrap_or_else(|| root.into()),
            source,
        })?;
    if config.project_name.is_empty() && primary.is_none() {
        config.project_name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "untitled".into());
    }
    let issues = config.validate();
    if !issues.is_empty() {
        return Err(ConfigError::Invalid(issues));
    }
    Ok(LoadedConfig {
        config,
        sources: ConfigSources { primary, local },
        migrated_from: (from != CURRENT_SCHEMA_VERSION).then_some(from),
    })
}

/// Atomically write `config` to `.maker/config.json` (temp file + rename).
pub fn save(root: &Path, config: &ProjectConfig) -> Result<PathBuf, ConfigError> {
    let issues = config.validate();
    if !issues.is_empty() {
        return Err(ConfigError::Invalid(issues));
    }
    let dir = root.join(CONFIG_DIR);
    let io = |path: &Path| {
        let path = path.to_path_buf();
        move |source| ConfigError::Io { path, source }
    };
    fs::create_dir_all(&dir).map_err(io(&dir))?;
    let target = dir.join(CONFIG_FILE);
    let tmp = dir.join(format!(".{CONFIG_FILE}.tmp"));
    let mut text = serde_json::to_string_pretty(config).expect("config serializes");
    text.push('\n');
    {
        let mut f = fs::File::create(&tmp).map_err(io(&tmp))?;
        f.write_all(text.as_bytes()).map_err(io(&tmp))?;
        f.sync_all().map_err(io(&tmp))?;
    }
    fs::rename(&tmp, &target).map_err(io(&target))?;
    Ok(target)
}

/// Deep-merge `patch` into the untracked `.maker/config.local.json`
/// (machine-specific values such as the serial port). Atomic write.
pub fn save_local(root: &Path, patch: Value) -> Result<PathBuf, ConfigError> {
    let dir = root.join(CONFIG_DIR);
    let target = dir.join(LOCAL_CONFIG_FILE);
    let mut doc = if target.is_file() {
        Value::Object(read_object(&target)?)
    } else {
        Value::Object(Map::new())
    };
    merge(&mut doc, patch);
    let io = |path: &Path| {
        let path = path.to_path_buf();
        move |source| ConfigError::Io { path, source }
    };
    fs::create_dir_all(&dir).map_err(io(&dir))?;
    let tmp = dir.join(format!(".{LOCAL_CONFIG_FILE}.tmp"));
    let mut text = serde_json::to_string_pretty(&doc).expect("json serializes");
    text.push('\n');
    fs::write(&tmp, text).map_err(io(&tmp))?;
    fs::rename(&tmp, &target).map_err(io(&target))?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tmp_project(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mn-config-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(dir.join(CONFIG_DIR)).unwrap();
        dir
    }

    fn write(root: &Path, file: &str, v: Value) {
        fs::write(root.join(CONFIG_DIR).join(file), v.to_string()).unwrap();
    }

    #[test]
    fn defaults_when_no_file() {
        let root = tmp_project("defaults");
        let loaded = load(&root).unwrap();
        assert!(loaded.sources.primary.is_none());
        assert_eq!(loaded.config.serial.baud, 115_200);
        assert!(!loaded.config.build_actions_visible());
        assert!(loaded.config.project_name.starts_with("mn-config-defaults"));
    }

    #[test]
    fn local_overlay_wins_and_merges_deeply() {
        let root = tmp_project("overlay");
        write(
            &root,
            CONFIG_FILE,
            json!({"schema_version":1,"project_name":"blinky",
                   "build":{"enabled":true,"toolchain":"arduino-cli","fqbn":"arduino:avr:uno"},
                   "serial":{"baud":9600}}),
        );
        write(
            &root,
            LOCAL_CONFIG_FILE,
            json!({"schema_version": 99, "serial":{"port":"/dev/ttyACM0"}}),
        );
        let c = load(&root).unwrap().config;
        assert_eq!(c.serial.port.as_deref(), Some("/dev/ttyACM0"));
        assert_eq!(c.serial.baud, 9600);
        assert_eq!(c.schema_version, 1);
        assert!(c.build_actions_visible());
    }

    #[test]
    fn migrates_v0_and_preserves_unknown_sections() {
        let root = tmp_project("migrate");
        write(
            &root,
            CONFIG_FILE,
            json!({"name":"old","ai":{"chat_model":"registry:reasoning"}}),
        );
        let loaded = load(&root).unwrap();
        assert_eq!(loaded.migrated_from, Some(0));
        assert_eq!(loaded.config.project_name, "old");
        assert_eq!(
            loaded.config.extra["ai"]["chat_model"],
            json!("registry:reasoning")
        );
        let out = save(&root, &loaded.config).unwrap();
        let back: Value = serde_json::from_str(&fs::read_to_string(out).unwrap()).unwrap();
        assert_eq!(back["ai"]["chat_model"], json!("registry:reasoning"));
        assert_eq!(back["schema_version"], json!(1));
    }

    #[test]
    fn rejects_newer_schema() {
        let root = tmp_project("toonew");
        write(
            &root,
            CONFIG_FILE,
            json!({"schema_version":7,"project_name":"x"}),
        );
        assert!(matches!(
            load(&root),
            Err(ConfigError::TooNew { found: 7, .. })
        ));
    }

    #[test]
    fn validation_reports_every_issue() {
        let root = tmp_project("invalid");
        write(
            &root,
            CONFIG_FILE,
            json!({"schema_version":1,"project_name":"x","virtual_desktop":12,
                   "serial":{"baud":12345},
                   "build":{"enabled":true,"toolchain":"arduino-cli","sketch":"../escape"},
                   "ai":{"pool":{"allow_subscription_rotation":true}}}),
        );
        let Err(ConfigError::Invalid(issues)) = load(&root) else {
            panic!("expected validation failure")
        };
        let fields: Vec<_> = issues.iter().map(|i| i.field.as_str()).collect();
        assert_eq!(
            fields,
            [
                "virtual_desktop",
                "serial.baud",
                "build.fqbn",
                "build.sketch",
                "ai.pool.allow_subscription_rotation"
            ]
        );
    }

    #[test]
    fn unknown_toolchain_is_preserved_as_unsupported() {
        let c: ProjectConfig =
            serde_json::from_value(json!({"project_name":"r","build":{"toolchain":"zephyr-west"}}))
                .unwrap();
        assert_eq!(c.build.toolchain, Toolchain::Unsupported);
        for (name, t) in [("cargo", Toolchain::Cargo), ("custom_script", Toolchain::CustomScript), ("custom-script", Toolchain::CustomScript), ("platformio", Toolchain::Platformio)] {
            let c: ProjectConfig = serde_json::from_value(json!({"project_name":"r","build":{"toolchain":name}})).unwrap();
            assert_eq!(c.build.toolchain, t, "{name}");
        }
        assert_eq!(serde_json::to_value(Toolchain::CustomScript).unwrap(), json!("custom_script"));
    }
}
