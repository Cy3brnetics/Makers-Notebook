//! OBD-II (Phase 10, §3.14.7) through ELM327-compatible adapters (ELM327
//! v1.x–2.x and clones, STN11xx/21xx) over USB serial or Wi-Fi TCP (port
//! 35000).
//!
//! Covers SAE J1979 mode 01 live data (standard PID formulas), 03/07/0A
//! trouble codes, 04 clear (guarded: confirmed by a person and refused unless
//! the vehicle reports 0 km/h), and 09 VIN. Manufacturer PIDs come from
//! declarative profiles (`*.maker-obd-profile.json`) whose formulas are
//! evaluated by a small arithmetic interpreter, never as code.
//!
//! Read-only apart from the guarded clear: no mode 08 actuator tests, no
//! writes to ECUs.

pub mod dtc;
pub mod elm;
pub mod formula;
pub mod pid;
pub mod profile;
pub mod session;

#[derive(Debug, thiserror::Error)]
pub enum ObdError {
    #[error("serial: {0}")]
    Serial(#[from] serialport::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("no reply from the adapter within {0} ms (is it an ELM327, and is the ignition on?)")]
    Timeout(u64),
    #[error("{0}")]
    Adapter(String),
    #[error("{0}")]
    Refused(String),
    #[error("{0}")]
    Format(String),
}

pub type Result<T> = std::result::Result<T, ObdError>;

/// Hex digits to bytes, ignoring spaces. `None` if anything else is in the way.
pub fn hex_bytes(s: &str) -> Option<Vec<u8>> {
    let h: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    // ASCII only, or byte-pair slicing splits a character (found by fuzzing).
    if h.is_empty() || !h.is_ascii() || !h.len().is_multiple_of(2) {
        return None;
    }
    (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).ok()).collect()
}
