//! Diagnostic trouble codes: decoding mode 03/07/0A replies and a small
//! offline description table of common generic (SAE-defined) codes. Projects
//! add their own as `.maker/obd/dtc.csv` (`code,description`). Manufacturer
//! codes (P1xxx, B/C/U with a 1 or 3) have no generic meaning.

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Dtc {
    pub code: String,
    pub description: Option<String>,
    /// SAE-defined meaning (second digit 0 or 2) vs. manufacturer-specific.
    pub generic: bool,
}

/// Two bytes → "P0301".
pub fn code(a: u8, b: u8) -> String {
    let sys = ['P', 'C', 'B', 'U'][(a >> 6) as usize];
    format!("{sys}{}{:X}{:02X}", (a >> 4) & 0x3, a & 0x0f, b)
}

/// Codes in a reply to mode 03 (0x43), 07 (0x47) or 0A (0x4A). CAN replies
/// carry a count byte after the mode; older protocols do not. `0000` pads.
pub fn parse(reply: &[u8], can: bool) -> Vec<String> {
    if reply.is_empty() || !matches!(reply[0], 0x43 | 0x47 | 0x4a) {
        return Vec::new();
    }
    let body = if can && reply.len() >= 2 && (reply.len() - 2).is_multiple_of(2) { &reply[2..] } else { &reply[1..] };
    body.as_chunks::<2>().0.iter().filter(|p| **p != [0, 0]).map(|p| code(p[0], p[1])).collect()
}

pub fn describe(code: &str, extra: &[(String, String)]) -> Dtc {
    let generic = matches!(code.as_bytes().get(1), Some(b'0') | Some(b'2'));
    let description = extra.iter().find(|(c, _)| c.eq_ignore_ascii_case(code)).map(|(_, d)| d.clone()).or_else(|| {
        COMMON.iter().find(|(c, _)| *c == code).map(|(_, d)| d.to_string()).or_else(|| {
            // P0301–P0312: cylinder N misfire.
            code.strip_prefix("P03").and_then(|n| n.parse::<u32>().ok()).filter(|n| (1..=12).contains(n)).map(|n| format!("Cylinder {n} misfire detected"))
        })
    });
    Dtc { code: code.to_string(), description, generic }
}

/// Parse a `code,description` CSV (header optional).
pub fn load_csv(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| l.split_once(','))
        .map(|(c, d)| (c.trim().to_ascii_uppercase(), d.trim().trim_matches('"').to_string()))
        .filter(|(c, _)| c.len() == 5 && c.starts_with(['P', 'C', 'B', 'U']))
        .collect()
}

/// Common generic powertrain codes (SAE J2012 wording, abbreviated).
const COMMON: &[(&str, &str)] = &[
    ("P0100", "Mass air flow circuit malfunction"),
    ("P0101", "Mass air flow circuit range/performance"),
    ("P0102", "Mass air flow circuit low input"),
    ("P0103", "Mass air flow circuit high input"),
    ("P0106", "Manifold absolute pressure circuit range/performance"),
    ("P0107", "Manifold absolute pressure circuit low input"),
    ("P0108", "Manifold absolute pressure circuit high input"),
    ("P0110", "Intake air temperature circuit malfunction"),
    ("P0112", "Intake air temperature circuit low input"),
    ("P0113", "Intake air temperature circuit high input"),
    ("P0115", "Engine coolant temperature circuit malfunction"),
    ("P0117", "Engine coolant temperature circuit low input"),
    ("P0118", "Engine coolant temperature circuit high input"),
    ("P0120", "Throttle position sensor circuit malfunction"),
    ("P0121", "Throttle position sensor circuit range/performance"),
    ("P0125", "Insufficient coolant temperature for closed loop fuel control"),
    ("P0128", "Coolant temperature below thermostat regulating temperature"),
    ("P0130", "O2 sensor circuit malfunction (bank 1 sensor 1)"),
    ("P0131", "O2 sensor circuit low voltage (bank 1 sensor 1)"),
    ("P0132", "O2 sensor circuit high voltage (bank 1 sensor 1)"),
    ("P0133", "O2 sensor circuit slow response (bank 1 sensor 1)"),
    ("P0134", "O2 sensor circuit no activity detected (bank 1 sensor 1)"),
    ("P0135", "O2 sensor heater circuit malfunction (bank 1 sensor 1)"),
    ("P0136", "O2 sensor circuit malfunction (bank 1 sensor 2)"),
    ("P0141", "O2 sensor heater circuit malfunction (bank 1 sensor 2)"),
    ("P0155", "O2 sensor heater circuit malfunction (bank 2 sensor 1)"),
    ("P0171", "System too lean (bank 1)"),
    ("P0172", "System too rich (bank 1)"),
    ("P0174", "System too lean (bank 2)"),
    ("P0175", "System too rich (bank 2)"),
    ("P0300", "Random/multiple cylinder misfire detected"),
    ("P0325", "Knock sensor 1 circuit malfunction (bank 1)"),
    ("P0335", "Crankshaft position sensor A circuit malfunction"),
    ("P0340", "Camshaft position sensor circuit malfunction"),
    ("P0400", "Exhaust gas recirculation flow malfunction"),
    ("P0401", "Exhaust gas recirculation flow insufficient"),
    ("P0402", "Exhaust gas recirculation flow excessive"),
    ("P0411", "Secondary air injection system incorrect flow"),
    ("P0420", "Catalyst system efficiency below threshold (bank 1)"),
    ("P0430", "Catalyst system efficiency below threshold (bank 2)"),
    ("P0440", "Evaporative emission control system malfunction"),
    ("P0441", "Evaporative emission control system incorrect purge flow"),
    ("P0442", "Evaporative emission control system leak detected (small leak)"),
    ("P0446", "Evaporative emission control system vent control circuit malfunction"),
    ("P0455", "Evaporative emission control system leak detected (gross leak)"),
    ("P0456", "Evaporative emission control system leak detected (very small leak)"),
    ("P0500", "Vehicle speed sensor malfunction"),
    ("P0505", "Idle control system malfunction"),
    ("P0506", "Idle control system RPM lower than expected"),
    ("P0507", "Idle control system RPM higher than expected"),
    ("P0562", "System voltage low"),
    ("P0563", "System voltage high"),
    ("P0600", "Serial communication link malfunction"),
    ("P0700", "Transmission control system malfunction"),
    ("P0705", "Transmission range sensor circuit malfunction"),
    ("P0715", "Input/turbine speed sensor circuit malfunction"),
    ("P0740", "Torque converter clutch circuit malfunction"),
    ("U0100", "Lost communication with ECM/PCM A"),
    ("U0101", "Lost communication with TCM"),
    ("U0121", "Lost communication with anti-lock brake system module"),
    ("U0140", "Lost communication with body control module"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_codes() {
        assert_eq!(code(0x03, 0x01), "P0301");
        assert_eq!(code(0x41, 0x23), "C0123");
        assert_eq!(code(0x91, 0x00), "B1100");
        assert_eq!(code(0xc1, 0x00), "U0100");
        // CAN: 43 <count> codes…
        assert_eq!(parse(&[0x43, 0x02, 0x01, 0x71, 0x04, 0x20], true), ["P0171", "P0420"]);
        // Older protocols: 43 then three pairs, padded with zeros.
        assert_eq!(parse(&[0x43, 0x01, 0x33, 0x00, 0x00, 0x00, 0x00], false), ["P0133"]);
        assert!(parse(&[0x41, 0x00], true).is_empty());
    }

    #[test]
    fn descriptions() {
        assert_eq!(describe("P0420", &[]).description.as_deref(), Some("Catalyst system efficiency below threshold (bank 1)"));
        assert_eq!(describe("P0304", &[]).description.as_deref(), Some("Cylinder 4 misfire detected"));
        let d = describe("P1234", &[]);
        assert!(!d.generic && d.description.is_none());
        let extra = load_csv("code,description\nP1234,Fuel pump module (my car)\nbad,row\n");
        assert_eq!(describe("P1234", &extra).description.as_deref(), Some("Fuel pump module (my car)"));
    }
}
