//! Vehicle profiles (`*.maker-obd-profile.json`, format 1): extra PIDs with
//! a request, an optional ECU header and a formula.
//!
//! ```json
//! { "format": 1, "name": "My car", "pids": [
//!   { "key": "trans_temp", "name": "Transmission temperature", "unit": "°C",
//!     "header": "7E1", "request": "221E1C", "formula": "(256*A+B)/16-40" } ] }
//! ```
//! `request` is the hex request; the reply's echo (request mode + 0x40 and the
//! PID bytes) is stripped before A, B… are assigned.

use crate::formula::{self, Expr};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CustomPid {
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub unit: String,
    /// CAN header for physical addressing (`7E0`); default broadcast.
    #[serde(default)]
    pub header: Option<String>,
    pub request: String,
    pub formula: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub format: u32,
    pub name: String,
    #[serde(default)]
    pub pids: Vec<CustomPid>,
}

impl Profile {
    pub fn parse(text: &str) -> Result<Profile, String> {
        let p: Profile = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if p.format != 1 {
            return Err(format!("format {} (expected 1)", p.format));
        }
        for c in &p.pids {
            c.check()?;
        }
        Ok(p)
    }
}

impl CustomPid {
    pub fn check(&self) -> Result<Expr, String> {
        let hex = |s: &str| !s.is_empty() && s.len().is_multiple_of(2) && s.chars().all(|c| c.is_ascii_hexdigit());
        if !hex(&self.request) || self.request.len() > 16 {
            return Err(format!("{}: request must be hex bytes", self.key));
        }
        // Only reading services: 01 (current data), 09 (vehicle info), 21/22 (read data by id).
        if !matches!(&self.request[..2], "01" | "09" | "21" | "22") {
            return Err(format!("{}: only read requests (01, 09, 21, 22) are allowed", self.key));
        }
        if let Some(h) = &self.header {
            if !(h.len() == 3 || h.len() == 6 || h.len() == 8) || !h.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(format!("{}: header must be 3, 6 or 8 hex digits", self.key));
            }
        }
        formula::parse(&self.formula).map_err(|e| format!("{}: {e}", self.key))
    }

    /// Decode a reply to this request.
    pub fn decode(&self, reply: &[u8]) -> Result<f64, String> {
        let req = crate::hex_bytes(&self.request).ok_or("bad request")?;
        if reply.len() < req.len() || reply[0] != req[0] + 0x40 || reply[1..req.len()] != req[1..] {
            return Err(format!("reply does not answer {}", self.request));
        }
        formula::eval(&self.check()?, &reply[req.len()..])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_pids() {
        let p = Profile::parse(r#"{"format":1,"name":"Car","pids":[{"key":"trans","name":"Trans temp","unit":"°C","header":"7E1","request":"221E1C","formula":"(256*A+B)/16-40"}]}"#).unwrap();
        assert_eq!(p.pids[0].decode(&[0x62, 0x1e, 0x1c, 0x05, 0x00]).unwrap(), 40.0);
        assert!(p.pids[0].decode(&[0x62, 0x1e, 0x1d, 0x05, 0x00]).is_err());
        assert!(Profile::parse(r#"{"format":1,"name":"x","pids":[{"key":"k","name":"n","request":"04","formula":"A"}]}"#).is_err(), "clear codes is not a read");
        assert!(Profile::parse(r#"{"format":1,"name":"x","pids":[{"key":"k","name":"n","request":"2E1234","formula":"A"}]}"#).is_err(), "write by id");
    }
}
