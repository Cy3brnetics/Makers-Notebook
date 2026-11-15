//! SCPI instrument bridge (Phase 10, §3.14.4): bench multimeters, power
//! supplies and electronic loads over USB serial, raw TCP (LXI port 5025) or
//! Linux USBTMC (`/dev/usbtmc0`).
//!
//! Instruments are described by declarative profiles (`*.maker-scpi.json`):
//! command templates for each action, so a Korad that speaks its own dialect
//! and a Rigol that speaks SCPI drive the same UI. Profiles never contain
//! logic. Anything that turns an output on is started by a person: the
//! app's UI asks for confirmation, flows and schedules cannot call it, and the
//! AI only reaches it through the MCP gateway's approval and device limits.

pub mod battery;
pub mod profile;
pub mod scope;
pub mod sweep;
pub mod transport;

pub use profile::{Kind, Profile};
pub use sweep::{Plan, Point};
pub use transport::{Conn, Transport};

#[derive(Debug, thiserror::Error)]
pub enum ScpiError {
    #[error("serial: {0}")]
    Serial(#[from] serialport::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("no reply to \"{0}\" within {1} ms")]
    Timeout(String, u64),
    #[error("profile: {0}")]
    Profile(String),
    #[error("\"{0}\" is not supported by {1}")]
    Unsupported(String, String),
    #[error("reply \"{0}\" has no number in it")]
    NotANumber(String),
    #[error("{0}")]
    Refused(String),
    #[error("stopped")]
    Cancelled,
}

pub type Result<T> = std::result::Result<T, ScpiError>;

/// First number in an instrument reply: "+1.23450E+00", "05.00", "CH1:5.000", "1.2V".
pub fn parse_number(reply: &str) -> Option<f64> {
    let b = reply.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let starts = c.is_ascii_digit() || ((c == b'-' || c == b'+' || c == b'.') && b.get(i + 1).is_some_and(|n| n.is_ascii_digit() || *n == b'.'));
        // Skip digits that are part of a word like "CH1:" (a letter right before).
        if starts && !(i > 0 && b[i - 1].is_ascii_alphabetic() && c.is_ascii_digit() && b.get(i + 1) == Some(&b':')) {
            let mut j = i + 1;
            while j < b.len() && (b[j].is_ascii_digit() || b[j] == b'.' || ((b[j] == b'e' || b[j] == b'E') && b.get(j + 1).is_some_and(|n| n.is_ascii_digit() || *n == b'-' || *n == b'+')) || ((b[j] == b'-' || b[j] == b'+') && (b[j - 1] == b'e' || b[j - 1] == b'E'))) {
                j += 1;
            }
            if let Ok(v) = reply[i..j].parse::<f64>() {
                return Some(v);
            }
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_in_replies() {
        assert_eq!(parse_number("+1.23450E+00"), Some(1.2345));
        assert_eq!(parse_number("05.00"), Some(5.0));
        assert_eq!(parse_number("CH1:5.000"), Some(5.0));
        assert_eq!(parse_number("-2.5e-3\n"), Some(-0.0025));
        assert_eq!(parse_number("1.2V"), Some(1.2));
        assert_eq!(parse_number("ERR"), None);
        assert_eq!(parse_number("9.9E37"), Some(9.9e37));
    }
}
