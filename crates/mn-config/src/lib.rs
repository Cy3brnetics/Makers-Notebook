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
    /// PlatformIO (`pio run`), run by `mn-build`.
    Platformio,
    /// CMake configure + build, run by `mn-build`.
    Cmake,
    /// GNU Make, run by `mn-build`.
    Make,
    /// Cargo (Rust embedded), run by `mn-build`.
    Cargo,
    /// `build.custom_build_command` / `custom_flash_command`, run by `mn-build`.
    #[serde(rename = "custom_script", alias = "custom-script")]
    CustomScript,
    /// A toolchain name this version does not know (e.g. from a newer app).
    /// Accepted, Verify/Upload stay hidden, and saving keeps the original name.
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
    /// Named verification commands (type check, tests, lints). They run only
    /// when the user, or an agent the user approved, asks for one by id.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<Check>,
    /// Self-upgrade settings, used only when the project is the app's own source checkout.
    #[serde(skip_serializing_if = "UpgradeConfig::is_default")]
    pub upgrade: UpgradeConfig,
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
            checks: Vec::new(),
            upgrade: UpgradeConfig::default(),
            extra: BTreeMap::new(),
        }
    }
}

/// Self-upgrade (self-hosting roadmap S5): how the app rebuilds itself when
/// the open project is its own source checkout. Every field is optional; the
/// app has defaults for its own repository. Nothing here runs on its own: the
/// user starts an upgrade from the Self-upgrade panel and confirms it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct UpgradeConfig {
    /// Build command lines, run through the shell in the project root, one
    /// after another. The app's default build when empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<String>,
    /// Seconds each build command may take.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build_timeout_secs: Option<u64>,
    /// Seconds the new binary has to pass its self-test.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub self_test_timeout_secs: Option<u64>,
    /// Seconds the new instance has to report healthy after the switch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub health_timeout_secs: Option<u64>,
    /// Command line of a live-reload session (`npx tauri dev` when absent).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_command: Option<String>,
    /// Keys this build does not know, kept so a round-trip never deletes them.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl UpgradeConfig {
    pub const MAX_COMMANDS: usize = 8;
    pub const DEFAULT_BUILD_TIMEOUT_SECS: u64 = 30 * 60;
    pub const DEFAULT_SELF_TEST_TIMEOUT_SECS: u64 = 90;
    pub const DEFAULT_HEALTH_TIMEOUT_SECS: u64 = 60;
    /// Allowed range of `self_test_timeout_secs` and `health_timeout_secs`.
    pub const WAIT_RANGE_SECS: std::ops::RangeInclusive<u64> = 5..=600;

    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    pub fn build_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.build_timeout_secs.unwrap_or(Self::DEFAULT_BUILD_TIMEOUT_SECS))
    }

    pub fn self_test_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.self_test_timeout_secs.unwrap_or(Self::DEFAULT_SELF_TEST_TIMEOUT_SECS))
    }

    pub fn health_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.health_timeout_secs.unwrap_or(Self::DEFAULT_HEALTH_TIMEOUT_SECS))
    }
}

/// Problems in an `upgrade` section, with fields named `upgrade.<field>`.
pub fn validate_upgrade(u: &UpgradeConfig) -> Vec<ValidationIssue> {
    let mut issues = Vec::new();
    let mut push = |field: String, message: String| issues.push(ValidationIssue { field, message });
    let bad_command = |c: &str| -> Option<String> {
        if c.trim().is_empty() {
            Some("must not be empty".into())
        } else if c.len() > Check::MAX_COMMAND_LEN || c.contains('\0') {
            Some(format!("at most {} characters", Check::MAX_COMMAND_LEN))
        } else {
            None
        }
    };
    if u.commands.len() > UpgradeConfig::MAX_COMMANDS {
        push("upgrade.commands".into(), format!("at most {} commands, got {}", UpgradeConfig::MAX_COMMANDS, u.commands.len()));
    }
    for (i, c) in u.commands.iter().enumerate() {
        if let Some(m) = bad_command(c) {
            push(format!("upgrade.commands[{i}]"), m);
        }
    }
    if let Some(m) = u.live_command.as_deref().and_then(bad_command) {
        push("upgrade.live_command".into(), m);
    }
    if let Some(t) = u.build_timeout_secs {
        if !(10..=Check::MAX_TIMEOUT_SECS).contains(&t) {
            push("upgrade.build_timeout_secs".into(), format!("must be 10..={}, got {t}", Check::MAX_TIMEOUT_SECS));
        }
    }
    for (name, value) in [("self_test_timeout_secs", u.self_test_timeout_secs), ("health_timeout_secs", u.health_timeout_secs)] {
        if let Some(t) = value {
            if !UpgradeConfig::WAIT_RANGE_SECS.contains(&t) {
                push(format!("upgrade.{name}"), format!("must be {}..={}, got {t}", UpgradeConfig::WAIT_RANGE_SECS.start(), UpgradeConfig::WAIT_RANGE_SECS.end()));
            }
        }
    }
    issues
}

/// One named project check: a command line the user saved, run on request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Check {
    /// Stable name used by the UI and by tools: letters, digits, `-`, `_`, `.`.
    pub id: String,
    /// What the UI shows; the id when empty.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// Command line, run through the shell in `cwd`.
    pub command: String,
    /// Working directory relative to the project root (the root when absent).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Regex for diagnostics, with the named groups of `custom_script` builds:
    /// `file`, `line`, `col`, `severity`, `message`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_regex: Option<String>,
    /// Seconds before the run is stopped ([`Check::DEFAULT_TIMEOUT_SECS`] when absent).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
}

impl Check {
    pub const DEFAULT_TIMEOUT_SECS: u64 = 600;
    pub const MAX_TIMEOUT_SECS: u64 = 4 * 60 * 60;
    pub const MAX_CHECKS: usize = 32;
    pub const MAX_ID_LEN: usize = 48;
    pub const MAX_COMMAND_LEN: usize = 2000;

    pub fn new(id: &str, command: &str) -> Self {
        Check { id: id.into(), label: command.into(), command: command.into(), ..Check::default() }
    }

    /// The label, or the id when no label was given.
    pub fn title(&self) -> &str {
        if self.label.trim().is_empty() {
            &self.id
        } else {
            &self.label
        }
    }

    pub fn timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.timeout_secs.unwrap_or(Self::DEFAULT_TIMEOUT_SECS))
    }

    /// The working directory, `.` for the project root.
    pub fn dir(&self) -> &str {
        self.cwd.as_deref().map(str::trim).filter(|d| !d.is_empty()).unwrap_or(".")
    }
}

/// True for a relative path with no `..`, drive or root component.
fn inside_project(p: &str) -> bool {
    use std::path::Component;
    let p = p.replace('\\', "/");
    let b = p.as_bytes();
    let drive = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
    !drive && !p.starts_with('/') && !p.contains('\0') && Path::new(&p).components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

/// Problems in a `checks` list, with fields named `checks[i].<field>`.
pub fn validate_checks(checks: &[Check]) -> Vec<ValidationIssue> {
    let mut issues = Vec::new();
    let mut push = |field: String, message: String| issues.push(ValidationIssue { field, message });
    if checks.len() > Check::MAX_CHECKS {
        push("checks".into(), format!("at most {} checks, got {}", Check::MAX_CHECKS, checks.len()));
    }
    let mut seen = std::collections::BTreeSet::new();
    for (i, c) in checks.iter().enumerate() {
        let f = |name: &str| format!("checks[{i}].{name}");
        if c.id.is_empty() {
            push(f("id"), "must not be empty".into());
        } else if c.id.len() > Check::MAX_ID_LEN || !c.id.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.')) || c.id.starts_with(['.', '-']) {
            push(f("id"), format!("use letters, digits, '-', '_' and '.', starting with a letter, digit or '_' (at most {} characters), got {:?}", Check::MAX_ID_LEN, c.id));
        } else if !seen.insert(c.id.as_str()) {
            push(f("id"), format!("duplicate id {:?}", c.id));
        }
        if c.command.trim().is_empty() {
            push(f("command"), "must not be empty".into());
        } else if c.command.len() > Check::MAX_COMMAND_LEN || c.command.contains('\0') {
            push(f("command"), format!("at most {} characters", Check::MAX_COMMAND_LEN));
        }
        if c.label.len() > 200 {
            push(f("label"), "at most 200 characters".into());
        }
        if let Some(d) = &c.cwd {
            if !inside_project(d) {
                push(f("cwd"), "must be a relative path inside the project".into());
            }
        }
        if let Some(re) = &c.error_regex {
            if re.trim().is_empty() || re.len() > 1000 {
                push(f("error_regex"), "must be 1 to 1000 characters; remove it to use the built-in parsers".into());
            }
        }
        if let Some(t) = c.timeout_secs {
            if !(1..=Check::MAX_TIMEOUT_SECS).contains(&t) {
                push(f("timeout_secs"), format!("must be 1..={}, got {t}", Check::MAX_TIMEOUT_SECS));
            }
        }
    }
    issues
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
        issues.extend(validate_checks(&self.checks));
        issues.extend(validate_upgrade(&self.upgrade));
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
    // A toolchain this version does not know (from a newer app) is written
    // back under its original name, not as "unsupported". (Rare, so the
    // key-sorting round trip through `Value` is only paid here.)
    if config.build.toolchain == Toolchain::Unsupported {
        let old = read_object(&target).ok().and_then(|o| o.get("build")?.get("toolchain").cloned());
        let mut doc = serde_json::to_value(config).expect("config serializes");
        if let (Some(old), Some(b)) = (old, doc.get_mut("build").and_then(Value::as_object_mut)) {
            b.insert("toolchain".into(), old);
            text = serde_json::to_string_pretty(&doc).expect("config serializes");
        }
    }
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
    fn checks_round_trip_and_default_to_none() {
        let root = tmp_project("checks");
        assert!(load(&root).unwrap().config.checks.is_empty(), "a project without config has no checks");
        write(
            &root,
            CONFIG_FILE,
            json!({"schema_version":1,"project_name":"x","checks":[
                {"id":"check","label":"Type check","command":"npm run check"},
                {"id":"rust.clippy","command":"cargo clippy --workspace","cwd":"crates","timeout_secs":900,
                 "error_regex":"^(?P<file>[^:]+):(?P<line>\\d+): (?P<message>.*)$"}]}),
        );
        let c = load(&root).unwrap().config;
        assert_eq!(c.checks.len(), 2);
        assert_eq!((c.checks[0].title(), c.checks[0].dir(), c.checks[0].timeout().as_secs()), ("Type check", ".", Check::DEFAULT_TIMEOUT_SECS));
        assert_eq!((c.checks[1].title(), c.checks[1].dir(), c.checks[1].timeout().as_secs()), ("rust.clippy", "crates", 900));
        assert!(!c.extra.contains_key("checks"), "typed, not left in extra");
        let back: Value = serde_json::from_str(&fs::read_to_string(save(&root, &c).unwrap()).unwrap()).unwrap();
        assert_eq!(back["checks"][0], json!({"id":"check","label":"Type check","command":"npm run check"}));
        assert_eq!(back["checks"][1]["cwd"], json!("crates"));
        // An empty list is not written at all.
        let mut none = c.clone();
        none.checks.clear();
        let back: Value = serde_json::from_str(&fs::read_to_string(save(&root, &none).unwrap()).unwrap()).unwrap();
        assert!(back.get("checks").is_none());
    }

    #[test]
    fn checks_validation() {
        let ok = |c: &Check| validate_checks(std::slice::from_ref(c)).is_empty();
        assert!(ok(&Check::new("test", "npm test")));
        assert!(ok(&Check { cwd: Some("crates/mn-config".into()), timeout_secs: Some(1), ..Check::new("a-b_c.1", "cargo test") }));
        for id in ["", "has space", "a/b", "../x", ".hidden", "-flag", "é", &"x".repeat(49)] {
            assert!(!ok(&Check::new(id, "true")), "id {id:?} must be rejected");
        }
        for cmd in ["", "   ", "\n\t"] {
            assert!(!ok(&Check::new("a", cmd)), "command {cmd:?} must be rejected");
        }
        for cwd in ["..", "../other", "a/../../b", "/etc", "/", "C:\\x", "a\\..\\..\\b"] {
            let c = Check { cwd: Some(cwd.into()), ..Check::new("a", "true") };
            let issues = validate_checks(&[c]);
            assert!(issues.iter().any(|i| i.field == "checks[0].cwd"), "cwd {cwd:?} must be rejected");
        }
        for t in [0, Check::MAX_TIMEOUT_SECS + 1] {
            assert!(!ok(&Check { timeout_secs: Some(t), ..Check::new("a", "true") }));
        }
        assert!(!ok(&Check { error_regex: Some(" ".into()), ..Check::new("a", "true") }));

        let dup = validate_checks(&[Check::new("a", "true"), Check::new("b", "true"), Check::new("a", "false")]);
        assert_eq!(dup.len(), 1);
        assert_eq!((dup[0].field.as_str(), dup[0].message.as_str()), ("checks[2].id", "duplicate id \"a\""));
        let many: Vec<Check> = (0..=Check::MAX_CHECKS).map(|i| Check::new(&format!("c{i}"), "true")).collect();
        assert!(validate_checks(&many).iter().any(|i| i.field == "checks"));

        // Load and save both refuse an invalid list.
        let root = tmp_project("badchecks");
        write(&root, CONFIG_FILE, json!({"schema_version":1,"project_name":"x","checks":[{"id":"a","command":""},{"id":"a","command":"x","cwd":"../y"}]}));
        let Err(ConfigError::Invalid(issues)) = load(&root) else { panic!("expected validation failure") };
        let fields: Vec<_> = issues.iter().map(|i| i.field.as_str()).collect();
        assert_eq!(fields, ["checks[0].command", "checks[1].id", "checks[1].cwd"]);
        let mut cfg = ProjectConfig::named("x");
        cfg.checks = vec![Check::new("", "true")];
        assert!(matches!(save(&root, &cfg), Err(ConfigError::Invalid(_))));
    }

    #[test]
    fn upgrade_section_round_trips_and_validates() {
        let root = tmp_project("upgrade");
        let none = load(&root).unwrap().config;
        assert!(none.upgrade.is_default());
        assert_eq!((none.upgrade.build_timeout().as_secs(), none.upgrade.self_test_timeout().as_secs(), none.upgrade.health_timeout().as_secs()), (1800, 90, 60));
        write(
            &root,
            CONFIG_FILE,
            json!({"schema_version":1,"project_name":"x","upgrade":{
                "commands":["npx tauri build --debug --no-bundle","cargo build -p mn-mcp"],
                "build_timeout_secs":900,"self_test_timeout_secs":45,"health_timeout_secs":30,
                "live_command":"npx tauri dev","future_key":{"a":1}}}),
        );
        let c = load(&root).unwrap().config;
        assert_eq!(c.upgrade.commands.len(), 2);
        assert_eq!((c.upgrade.build_timeout().as_secs(), c.upgrade.self_test_timeout().as_secs(), c.upgrade.health_timeout().as_secs()), (900, 45, 30));
        assert_eq!(c.upgrade.live_command.as_deref(), Some("npx tauri dev"));
        assert!(!c.extra.contains_key("upgrade"), "typed, not left in extra");
        let back: Value = serde_json::from_str(&fs::read_to_string(save(&root, &c).unwrap()).unwrap()).unwrap();
        assert_eq!(back["upgrade"]["commands"][1], json!("cargo build -p mn-mcp"));
        assert_eq!(back["upgrade"]["future_key"], json!({"a":1}), "unknown keys survive a round-trip");
        // A default section is not written at all.
        let back: Value = serde_json::from_str(&fs::read_to_string(save(&root, &none).unwrap()).unwrap()).unwrap();
        assert!(back.get("upgrade").is_none());

        let fields = |u: &UpgradeConfig| validate_upgrade(u).into_iter().map(|i| i.field).collect::<Vec<_>>();
        assert!(fields(&UpgradeConfig::default()).is_empty());
        assert_eq!(fields(&UpgradeConfig { commands: vec!["true".into(), "  ".into(), "a\0b".into()], ..Default::default() }), ["upgrade.commands[1]", "upgrade.commands[2]"]);
        assert_eq!(fields(&UpgradeConfig { commands: vec!["true".into(); UpgradeConfig::MAX_COMMANDS + 1], ..Default::default() }), ["upgrade.commands"]);
        assert_eq!(fields(&UpgradeConfig { commands: vec!["x".repeat(Check::MAX_COMMAND_LEN + 1)], ..Default::default() }), ["upgrade.commands[0]"]);
        assert_eq!(fields(&UpgradeConfig { live_command: Some("".into()), ..Default::default() }), ["upgrade.live_command"]);
        for (b, s, h) in [(9, 4, 4), (Check::MAX_TIMEOUT_SECS + 1, 601, 601), (0, 0, 0)] {
            let u = UpgradeConfig { build_timeout_secs: Some(b), self_test_timeout_secs: Some(s), health_timeout_secs: Some(h), ..Default::default() };
            assert_eq!(fields(&u), ["upgrade.build_timeout_secs", "upgrade.self_test_timeout_secs", "upgrade.health_timeout_secs"]);
        }
        assert!(fields(&UpgradeConfig { build_timeout_secs: Some(10), self_test_timeout_secs: Some(5), health_timeout_secs: Some(600), ..Default::default() }).is_empty());

        // Load and save both refuse an invalid section.
        write(&root, CONFIG_FILE, json!({"schema_version":1,"project_name":"x","upgrade":{"commands":[""],"health_timeout_secs":1}}));
        let Err(ConfigError::Invalid(issues)) = load(&root) else { panic!("expected validation failure") };
        assert_eq!(issues.iter().map(|i| i.field.as_str()).collect::<Vec<_>>(), ["upgrade.commands[0]", "upgrade.health_timeout_secs"]);
        let mut cfg = ProjectConfig::named("x");
        cfg.upgrade.commands = vec![" ".into()];
        assert!(matches!(save(&root, &cfg), Err(ConfigError::Invalid(_))));
        // A wrong type is a JSON error, not a silent default.
        write(&root, CONFIG_FILE, json!({"schema_version":1,"project_name":"x","upgrade":{"commands":"npm run build"}}));
        assert!(matches!(load(&root), Err(ConfigError::Json { .. })));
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

    #[test]
    fn saving_keeps_an_unknown_toolchain_name() {
        let root = tmp_project("unknown-toolchain");
        write(&root, CONFIG_FILE, json!({"schema_version":1,"project_name":"r","build":{"enabled":true,"toolchain":"zephyr-west"}}));
        let mut c = load(&root).unwrap().config;
        assert_eq!(c.build.toolchain, Toolchain::Unsupported);
        c.project_name = "renamed".into();
        save(&root, &c).unwrap();
        let raw: Value = serde_json::from_str(&fs::read_to_string(root.join(CONFIG_DIR).join(CONFIG_FILE)).unwrap()).unwrap();
        assert_eq!(raw["build"]["toolchain"], json!("zephyr-west"));
        assert_eq!(raw["project_name"], json!("renamed"));
        assert!(!load(&root).unwrap().config.build_actions_visible());
    }
}
