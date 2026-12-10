//! Where things live, and the settings the daemon reads.
//!
//! - App data dir: `$BLADE_DATA`, else `$XDG_DATA_HOME/dev.makersnotebook.app`,
//!   else `~/.local/share/dev.makersnotebook.app` (the desktop app's dir).
//! - `<data>/daemon/config.json`: the daemon's own settings (projects,
//!   autonomy while the window is closed, heartbeat interval, Telegram).
//! - `<data>/assistant/settings.json`: the assistant's constitution
//!   settings, read only.

use mn_assistant::constitution::{Autonomy, Settings};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const APP_ID: &str = "dev.makersnotebook.app";

pub fn default_data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("BLADE_DATA").filter(|v| !v.is_empty()) {
        return PathBuf::from(d);
    }
    if let Some(x) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(x).join(APP_ID);
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    home.join(".local").join("share").join(APP_ID)
}

pub fn daemon_dir(data: &Path) -> PathBuf {
    data.join("daemon")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TelegramConfig {
    /// Run the bot at all.
    pub enabled: bool,
    /// Start the bot without the app by unlocking the key vault with the
    /// passphrase the user saved in the OS keychain. Off by default.
    pub start_without_app: bool,
}

impl Default for TelegramConfig {
    fn default() -> Self {
        TelegramConfig { enabled: true, start_without_app: false }
    }
}

/// Matrix: one direct room with a bot account (the token is in the key vault).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MatrixConfig {
    pub enabled: bool,
    pub homeserver: String,
    pub room: String,
    pub start_without_app: bool,
}

/// Signal through signal-cli (the account's keys stay with signal-cli).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SignalConfig {
    pub enabled: bool,
    /// The linked account, E.164.
    pub account: String,
    pub start_without_app: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileConfig {
    /// Project folders the daemon watches (flows, plans). The app adds the
    /// open project when it attaches.
    pub projects: Vec<PathBuf>,
    /// The most the daemon may do while the window is closed. The
    /// assistant's own setting still applies when it is lower.
    pub closed_autonomy: Autonomy,
    pub heartbeat_minutes: u64,
    pub stuck_hours: u64,
    /// Probe cluster nodes (TCP connect to the agent port).
    pub probe_nodes: bool,
    pub telegram: TelegramConfig,
    pub matrix: MatrixConfig,
    pub signal: SignalConfig,
    /// The email digest (the SMTP password is in the key vault).
    pub email: mn_channels::email::EmailConfig,
    pub email_start_without_app: bool,
    /// Agent CLIs the daemon may start for the manager while the window is
    /// closed (`claude-code`, `antigravity`, `codex`). Empty = none: steps
    /// wait for the app. They are cloud agents, so the assistant's "send
    /// project data to the cloud" setting must be on too.
    pub closed_workers: Vec<String>,
}

impl Default for FileConfig {
    fn default() -> Self {
        FileConfig {
            projects: vec![],
            closed_autonomy: Autonomy::Assist,
            heartbeat_minutes: 5,
            stuck_hours: 6,
            probe_nodes: true,
            telegram: TelegramConfig::default(),
            matrix: MatrixConfig::default(),
            signal: SignalConfig::default(),
            email: mn_channels::email::EmailConfig::default(),
            email_start_without_app: false,
            closed_workers: vec![],
        }
    }
}

impl FileConfig {
    pub fn path(data: &Path) -> PathBuf {
        daemon_dir(data).join("config.json")
    }

    pub fn load(data: &Path) -> Self {
        std::fs::read(Self::path(data)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, data: &Path) -> Result<(), String> {
        mn_channels::write_private(&Self::path(data), &serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    }

    /// Add a project folder (absolute, existing). Returns whether it was new.
    pub fn add_project(&mut self, p: &Path) -> bool {
        if !p.is_absolute() || !p.is_dir() || self.projects.iter().any(|x| x == p) {
            return false;
        }
        self.projects.push(p.to_path_buf());
        true
    }
}

/// The assistant's constitution settings (`<data>/assistant/settings.json`,
/// key `settings`). Defaults when missing or unreadable.
pub fn assistant_settings(data: &Path) -> Settings {
    let v: serde_json::Value = std::fs::read(data.join("assistant").join("settings.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    serde_json::from_value::<Settings>(v["settings"].clone()).map(|s| s.sanitized()).unwrap_or_default()
}

/// The assistant's morning briefing time, `HH:MM` (default 08:30).
pub fn morning_time(data: &Path) -> Option<(u32, u32)> {
    let v: serde_json::Value = std::fs::read(data.join("assistant").join("settings.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let t = v["prefs"]["morning_briefing"].as_str().unwrap_or("08:30");
    let (h, m) = t.split_once(':')?;
    let (h, m) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

/// Settings with autonomy capped while the window is closed.
pub fn effective(user: &Settings, cap: Autonomy, attached: bool) -> Settings {
    let mut s = user.clone();
    if !attached && s.autonomy > cap {
        s.autonomy = cap;
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autonomy_is_capped_while_closed() {
        let mut u = Settings { autonomy: Autonomy::Delegate, ..Settings::default() };
        assert_eq!(effective(&u, Autonomy::Assist, false).autonomy, Autonomy::Assist);
        assert_eq!(effective(&u, Autonomy::Assist, true).autonomy, Autonomy::Delegate);
        u.autonomy = Autonomy::Advise;
        assert_eq!(effective(&u, Autonomy::Delegate, false).autonomy, Autonomy::Advise);
    }

    #[test]
    fn reads_the_assistant_file() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("assistant")).unwrap();
        std::fs::write(d.path().join("assistant/settings.json"), r#"{"settings":{"autonomy":"delegate"},"prefs":{"morning_briefing":"07:15"}}"#).unwrap();
        assert_eq!(assistant_settings(d.path()).autonomy, Autonomy::Delegate);
        assert_eq!(morning_time(d.path()), Some((7, 15)));
        assert_eq!(assistant_settings(&d.path().join("nope")).autonomy, Autonomy::Assist);
    }
}
