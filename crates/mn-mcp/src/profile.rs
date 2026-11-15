//! Per-device safety profiles: `.maker/devices/*.json`.
//!
//! ```json
//! { "id": "bench-psu", "max_voltage": 5.5, "max_current": 1.0,
//!   "max_temp_c": 80, "allowed_tools": ["set_power_supply"] }
//! ```
//! These are a second line of defence; the instrument needs its own hardware
//! over-voltage and over-current protection.

use crate::tool::{Limit, LimitKind};
use serde::Deserialize;
use serde_json::Value;
use std::path::Path;

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct DeviceProfile {
    #[serde(default)]
    pub id: String,
    pub max_voltage: Option<f64>,
    pub max_current: Option<f64>,
    pub max_temp_c: Option<f64>,
    /// `None` = every tool permitted by approval; `Some` = only these.
    pub allowed_tools: Option<Vec<String>>,
}

/// Load the profile for `device`. `Ok(None)` when no profile file declares
/// it; `Err` when a file is unreadable or malformed (callers fail closed).
pub fn load(root: &Path, device: &str) -> Result<Option<DeviceProfile>, String> {
    let dir = root.join(".maker").join("devices");
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Ok(None);
    };
    let mut names: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
    names.sort();
    for p in names {
        let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        let mut prof: DeviceProfile = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))?;
        if prof.id.is_empty() {
            prof.id = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        }
        if prof.id == device {
            return Ok(Some(prof));
        }
    }
    Ok(None)
}

/// Check a call against the profile. `actuating` profiles must declare a
/// ceiling for every quantity the tool controls (missing = refuse).
pub fn check(profile: &DeviceProfile, tool: &str, args: &Value, limits: &[Limit], actuating: bool) -> Result<(), String> {
    if let Some(allowed) = &profile.allowed_tools {
        if !allowed.iter().any(|t| t == tool) {
            return Err(format!("device \"{}\" profile does not allow tool \"{tool}\"", profile.id));
        }
    }
    for l in limits {
        let Some(v) = args.get(&l.arg).and_then(Value::as_f64) else {
            continue;
        };
        let (max, label) = match l.kind {
            LimitKind::Voltage => (profile.max_voltage, "max_voltage"),
            LimitKind::Current => (profile.max_current, "max_current"),
            LimitKind::Thermal => (profile.max_temp_c, "max_temp_c"),
        };
        match max {
            Some(m) if v > m => {
                return Err(format!("{} = {v} exceeds {label} = {m} in the safety profile of \"{}\"", l.arg, profile.id));
            }
            None if actuating => {
                return Err(format!("safety profile of \"{}\" does not declare {label}; refusing to set {}", profile.id, l.arg));
            }
            _ => {}
        }
    }
    Ok(())
}
