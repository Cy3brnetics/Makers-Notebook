//! Subtractive fabrication (Phase 10, §3.28): GRBL 1.1 / FluidNC machines
//! over USB serial, SVG → laser G-code, Excellon → drilling G-code, and
//! height-map auto-levelling for PCB isolation milling.
//!
//! Motion is physical. Every move, job start and probe run in the app is a
//! person's explicit action; feed hold and reset are always one click away;
//! flows, schedules and the AI have no path to the machine.

pub mod drill;
pub mod dxf;
pub mod grbl;
pub mod level;
pub mod svg;

/// Format a coordinate for G-code: up to 4 decimals, no trailing zeros.
pub fn num(v: f64) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_string() }
}
