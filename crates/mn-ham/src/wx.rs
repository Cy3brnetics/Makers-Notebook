//! NOAA SWPC space weather JSON (services.swpc.noaa.gov): planetary K index,
//! 10.7 cm solar flux and sunspot number.

use serde::Serialize;
use serde_json::Value;

pub const KP_URL: &str = "https://services.swpc.noaa.gov/products/noaa-planetary-k-index.json";
pub const FLUX_URL: &str = "https://services.swpc.noaa.gov/json/f107_cm_flux.json";
pub const SSN_URL: &str = "https://services.swpc.noaa.gov/json/solar-cycle/observed-solar-cycle-indices.json";

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SpaceWeather {
    pub kp: Option<f64>,
    pub kp_time: Option<String>,
    pub a_index: Option<f64>,
    pub sfi: Option<f64>,
    pub sfi_time: Option<String>,
    pub ssn: Option<f64>,
    pub ssn_month: Option<String>,
    /// Plain-language reading of Kp for HF.
    pub conditions: Option<String>,
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

/// Latest Kp. Accepts the current object form and the older array-of-arrays form.
pub fn parse_kp(text: &str) -> Option<(f64, String, Option<f64>)> {
    let v: Value = serde_json::from_str(text).ok()?;
    let last = v.as_array()?.iter().rev().find(|r| r.is_object() || r.as_array().is_some_and(|a| a.first().and_then(Value::as_str) != Some("time_tag")))?;
    if let Some(o) = last.as_object() {
        Some((num(o.get("Kp")?)?, o.get("time_tag")?.as_str()?.to_string(), o.get("a_running").and_then(num)))
    } else {
        let a = last.as_array()?;
        Some((num(a.get(1)?)?, a.first()?.as_str()?.to_string(), a.get(2).and_then(num)))
    }
}

/// Newest 10.7 cm flux reading.
pub fn parse_flux(text: &str) -> Option<(f64, String)> {
    let v: Value = serde_json::from_str(text).ok()?;
    v.as_array()?.iter().filter_map(|r| Some((num(r.get("flux")?)?, r.get("time_tag")?.as_str()?.to_string()))).max_by(|a, b| a.1.cmp(&b.1))
}

/// Latest monthly sunspot number.
pub fn parse_ssn(text: &str) -> Option<(f64, String)> {
    let v: Value = serde_json::from_str(text).ok()?;
    v.as_array()?.iter().rev().find_map(|r| {
        let s = num(r.get("ssn")?)?;
        (s >= 0.0).then(|| Some((s, r.get("time-tag")?.as_str()?.to_string())))?
    })
}

pub fn conditions(kp: f64) -> &'static str {
    match kp {
        k if k < 2.0 => "quiet: good HF conditions",
        k if k < 4.0 => "unsettled: fair",
        k if k < 5.0 => "active: high latitudes degraded",
        k if k < 7.0 => "geomagnetic storm: HF disturbed, aurora possible",
        _ => "severe storm: HF blackout likely",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_both_kp_forms_flux_and_ssn() {
        let obj = r#"[{"time_tag":"2026-11-07T00:00:00","Kp":3.00,"a_running":15,"station_count":8},{"time_tag":"2026-11-07T03:00:00","Kp":2.33,"a_running":9,"station_count":8}]"#;
        assert_eq!(parse_kp(obj), Some((2.33, "2026-11-07T03:00:00".into(), Some(9.0))));
        let arr = r#"[["time_tag","Kp","a_running","station_count"],["2024-05-11 00:00:00.000","8.67","300","8"]]"#;
        assert_eq!(parse_kp(arr).unwrap().0, 8.67);
        let flux = r#"[{"time_tag":"2026-11-13T20:00:00","frequency":2800,"flux":119.0},{"time_tag":"2026-11-13T22:00:00","frequency":2800,"flux":1.18e2}]"#;
        assert_eq!(parse_flux(flux), Some((118.0, "2026-11-13T22:00:00".into())));
        let ssn = r#"[{"time-tag": "2026-09", "ssn": 120.1}, {"time-tag": "2026-10", "ssn": 98.4}, {"time-tag": "2026-11", "ssn": -1.0}]"#;
        assert_eq!(parse_ssn(ssn), Some((98.4, "2026-10".into())));
        assert!(parse_kp("not json").is_none());
        assert!(conditions(1.0).starts_with("quiet"));
    }
}
