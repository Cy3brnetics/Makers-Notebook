//! Declarative instrument profiles (`*.maker-scpi.json`, format 1).
//!
//! Command templates use `{ch}` for the channel and `{v}` / `{v:.3}` for the
//! value. Known actions: set_voltage, set_current, output_on, output_off,
//! measure_voltage, measure_voltage_ac, measure_current, measure_resistance,
//! measure_frequency, mode_cc. A profile lists only what its instrument does.

use crate::transport::Conn;
use crate::{parse_number, Result, ScpiError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Psu,
    Dmm,
    Load,
    Scope,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub format: u32,
    pub id: String,
    pub name: String,
    pub kind: Kind,
    /// Substrings of the `*IDN?` reply that identify this instrument.
    #[serde(default, rename = "match")]
    pub matcher: Vec<String>,
    #[serde(default)]
    pub about: String,
    #[serde(default = "one")]
    pub channels: u32,
    /// Line terminator; default "\n".
    #[serde(default)]
    pub terminator: Option<String>,
    /// Suggested serial baud rate.
    #[serde(default)]
    pub baud: Option<u32>,
    /// Pause after each command, ms.
    #[serde(default)]
    pub delay_ms: Option<u64>,
    pub cmd: BTreeMap<String, String>,
}

fn one() -> u32 {
    1
}

pub const ACTIONS: [&str; 22] = [
    "set_voltage", "set_current", "set_power", "set_resistance", "output_on", "output_off", "measure_voltage", "measure_voltage_ac", "measure_current", "measure_resistance", "measure_frequency", "mode_cc", "mode_cp", "mode_cr",
    // Oscilloscopes
    "wave_source", "wave_mode", "wave_format", "wave_preamble", "wave_data", "run", "stop", "single",
];

const BUILTIN: [&str; 6] = [
    include_str!("../profiles/rigol-ds1000z.maker-scpi.json"),
    include_str!("../profiles/generic-psu.maker-scpi.json"),
    include_str!("../profiles/rigol-dp800.maker-scpi.json"),
    include_str!("../profiles/korad-ka3005p.maker-scpi.json"),
    include_str!("../profiles/generic-dmm.maker-scpi.json"),
    include_str!("../profiles/generic-load.maker-scpi.json"),
];

pub fn builtin() -> Vec<Profile> {
    BUILTIN.iter().map(|s| Profile::parse(s).expect("built-in SCPI profile")).collect()
}

impl Profile {
    pub fn parse(text: &str) -> Result<Profile> {
        let p: Profile = serde_json::from_str(text).map_err(|e| ScpiError::Profile(e.to_string()))?;
        p.validate()?;
        Ok(p)
    }

    pub fn validate(&self) -> Result<()> {
        if self.format != 1 {
            return Err(ScpiError::Profile(format!("format {} (expected 1)", self.format)));
        }
        if self.id.trim().is_empty() || self.name.trim().is_empty() {
            return Err(ScpiError::Profile("id and name are required".into()));
        }
        if self.channels == 0 || self.channels > 8 {
            return Err(ScpiError::Profile("channels must be 1–8".into()));
        }
        for (k, v) in &self.cmd {
            if !ACTIONS.contains(&k.as_str()) {
                return Err(ScpiError::Profile(format!("unknown action \"{k}\"")));
            }
            if v.contains('\n') || v.contains('\r') {
                return Err(ScpiError::Profile(format!("\"{k}\" contains a line break")));
            }
            let needs_v = k.starts_with("set_");
            if needs_v != v.contains("{v") {
                return Err(ScpiError::Profile(format!("\"{k}\" must {}use {{v}}", if needs_v { "" } else { "not " })));
            }
        }
        if matches!(self.kind, Kind::Psu) && !(self.cmd.contains_key("output_off") && self.cmd.contains_key("set_voltage")) {
            return Err(ScpiError::Profile("a power supply profile needs set_voltage and output_off".into()));
        }
        if matches!(self.kind, Kind::Load) && !self.cmd.contains_key("output_off") {
            return Err(ScpiError::Profile("a load profile needs output_off".into()));
        }
        Ok(())
    }

    /// Does an `*IDN?` reply belong to this instrument?
    pub fn matches(&self, idn: &str) -> bool {
        let u = idn.to_ascii_uppercase();
        self.matcher.iter().any(|m| u.contains(&m.to_ascii_uppercase()))
    }

    pub fn supports(&self, action: &str) -> bool {
        self.cmd.contains_key(action)
    }

    /// Fill a command template. `v` is formatted with the template's precision.
    pub fn render(&self, action: &str, ch: u32, v: Option<f64>) -> Result<String> {
        let t = self.cmd.get(action).ok_or_else(|| ScpiError::Unsupported(action.into(), self.name.clone()))?;
        if ch == 0 || ch > self.channels {
            return Err(ScpiError::Refused(format!("channel {ch} (this instrument has {})", self.channels)));
        }
        let mut out = t.replace("{ch}", &ch.to_string());
        if let Some(start) = out.find("{v") {
            let end = start + out[start..].find('}').ok_or_else(|| ScpiError::Profile(format!("bad template {t}")))?;
            let spec = &out[start + 2..end];
            let v = v.ok_or_else(|| ScpiError::Refused(format!("{action} needs a value")))?;
            if !v.is_finite() || v < 0.0 {
                return Err(ScpiError::Refused(format!("{action}: {v} is not a valid setting")));
            }
            let text = match spec.strip_prefix(":.").and_then(|d| d.parse::<usize>().ok()) {
                Some(d) => format!("{v:.d$}"),
                None => format!("{v}"),
            };
            out.replace_range(start..=end, &text);
        }
        Ok(out)
    }

    /// Apply this profile's line settings to a connection.
    pub fn configure(&self, c: &mut Conn) {
        if let Some(t) = &self.terminator {
            c.terminator = t.clone();
        }
        c.delay = Duration::from_millis(self.delay_ms.unwrap_or(0));
    }

    pub fn send(&self, c: &mut Conn, action: &str, ch: u32, v: Option<f64>) -> Result<()> {
        c.write(&self.render(action, ch, v)?)
    }

    pub fn measure(&self, c: &mut Conn, action: &str, ch: u32) -> Result<f64> {
        let reply = c.query(&self.render(action, ch, None)?)?;
        parse_number(&reply).ok_or(ScpiError::NotANumber(reply))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_parse_and_render() {
        let all = builtin();
        assert_eq!(all.len(), 6);
        let korad = all.iter().find(|p| p.id == "korad-ka3005p").unwrap();
        assert_eq!(korad.render("set_voltage", 1, Some(5.0)).unwrap(), "VSET1:5.00");
        assert_eq!(korad.render("set_current", 1, Some(0.25)).unwrap(), "ISET1:0.250");
        assert!(korad.matches("KORAD KD3005P V2.0"));
        let rigol = all.iter().find(|p| p.id == "rigol-dp800").unwrap();
        assert_eq!(rigol.render("output_on", 2, None).unwrap(), ":OUTP CH2,ON");
        assert_eq!(rigol.render("measure_current", 3, None).unwrap(), ":MEAS:CURR? CH3");
        assert!(rigol.render("output_on", 4, None).is_err());
        assert!(rigol.render("set_voltage", 1, Some(-1.0)).is_err());
        assert!(rigol.render("set_voltage", 1, Some(f64::NAN)).is_err());
        let dmm = all.iter().find(|p| p.kind == Kind::Dmm).unwrap();
        assert!(dmm.render("output_on", 1, None).is_err());
    }

    #[test]
    fn rejects_bad_profiles() {
        let base = |cmd: &str, kind: &str| format!(r#"{{"format":1,"id":"x","name":"X","kind":"{kind}","cmd":{cmd}}}"#);
        assert!(Profile::parse(&base(r#"{"set_voltage":"V {v}","output_off":"O0"}"#, "psu")).is_ok());
        assert!(Profile::parse(&base(r#"{"set_voltage":"V {v}"}"#, "psu")).is_err(), "psu without output_off");
        assert!(Profile::parse(&base(r#"{"reboot":"*RST"}"#, "dmm")).is_err(), "unknown action");
        assert!(Profile::parse(&base(r#"{"measure_voltage":"MEAS?\n*RST"}"#, "dmm")).is_err(), "line break");
        assert!(Profile::parse(&base(r#"{"set_voltage":"VOLT 5","output_off":"O"}"#, "psu")).is_err(), "set without {{v}}");
    }
}
