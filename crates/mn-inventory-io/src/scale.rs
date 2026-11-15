//! Counting scales (§3.15.7): read a weight from a USB or RS-232 scale
//! that prints lines over a serial port (A&D, Ohaus, Kern, many generic
//! scales), for count-by-weight and spool weighing.

use serde::Serialize;
use std::io::{BufRead, Write};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Reading {
    pub grams: f64,
    pub stable: bool,
}

/// Parse one scale line. Understands `ST,GS,+  12.345 g`, `US,NT,-0.12kg`,
/// `+   12.34 g`, `W:   12.34 g`, Ohaus `   12.34 g  ?` (unstable), and
/// g / kg / mg / lb / oz / ct units. Lines without a unit are refused.
pub fn parse_line(line: &str) -> Option<Reading> {
    let l = line.trim();
    if l.is_empty() {
        return None;
    }
    let upper = l.to_uppercase();
    let unstable = upper.starts_with("US") || upper.contains(",US") || upper.ends_with('?') || upper.contains(" ? ") || upper.starts_with("SD");
    // Find the number: optional sign (possibly separated by spaces), digits, optional decimal point.
    let bytes: Vec<char> = l.chars().collect();
    let mut i = 0;
    let (mut sign, mut start) = (1.0, None);
    while i < bytes.len() {
        let c = bytes[i];
        if c == '-' {
            sign = -1.0;
        } else if c == '+' {
            sign = 1.0;
        } else if c.is_ascii_digit() {
            start = Some(i);
            break;
        } else if c.is_alphabetic() || c == ',' || c == ':' {
            sign = 1.0;
        }
        i += 1;
    }
    let s = start?;
    let mut e = s;
    while e < bytes.len() && (bytes[e].is_ascii_digit() || bytes[e] == '.') {
        e += 1;
    }
    let n: f64 = bytes[s..e].iter().collect::<String>().parse().ok()?;
    let unit: String = bytes[e..].iter().collect::<String>().trim().trim_end_matches('?').trim().to_lowercase();
    let factor = match unit.split_whitespace().next().unwrap_or("") {
        "g" | "gr" | "gram" | "grams" => 1.0,
        "kg" => 1000.0,
        "mg" => 0.001,
        "lb" | "lbs" => 453.592_37,
        "oz" => 28.349_523,
        "ct" => 0.2,
        _ => return None,
    };
    Some(Reading { grams: sign * n * factor, stable: !unstable })
}

/// Read until a stable weight arrives (or the last reading at `timeout`).
/// `command` (for example `P` or `IP`) is sent first for scales that print on request.
pub fn read(port: &str, baud: u32, command: Option<&str>, timeout: Duration) -> Result<Reading, String> {
    let p = serialport::new(port, baud).timeout(Duration::from_millis(250)).open().map_err(|e| format!("{port}: {e}"))?;
    let mut w = p.try_clone().map_err(|e| e.to_string())?;
    if let Some(c) = command.filter(|c| !c.is_empty()) {
        w.write_all(format!("{c}\r\n").as_bytes()).map_err(|e| e.to_string())?;
    }
    let mut r = std::io::BufReader::new(p);
    let end = Instant::now() + timeout;
    let mut last = None;
    let mut line = String::new();
    while Instant::now() < end {
        line.clear();
        match r.read_line(&mut line) {
            Ok(0) => continue,
            Ok(_) => {
                if let Some(x) = parse_line(&line) {
                    if x.stable {
                        return Ok(x);
                    }
                    last = Some(x);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    last.ok_or_else(|| "no weight from the scale (check the port, baud rate and whether it needs a print command)".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_formats() {
        let r = |s: &str| parse_line(s).unwrap();
        assert_eq!(r("ST,GS,+  0012.345 g"), Reading { grams: 12.345, stable: true });
        assert_eq!(r("US,NT,-   0.120kg"), Reading { grams: -120.0, stable: false });
        assert_eq!(r("+   12.34 g"), Reading { grams: 12.34, stable: true });
        assert_eq!(r("W:   5.5 g"), Reading { grams: 5.5, stable: true });
        assert_eq!(r("    12.34 g    ?"), Reading { grams: 12.34, stable: false });
        assert!((r("0.5 lb").grams - 226.796).abs() < 0.001);
        assert!(parse_line("12.34").is_none(), "no unit");
        assert!(parse_line("").is_none());
        assert!(parse_line("ERR 3").is_none());
    }
}
