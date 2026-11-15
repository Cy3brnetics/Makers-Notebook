//! A connected vehicle: init, VIN, supported PIDs, readings and codes.

use crate::dtc::{self, Dtc};
use crate::elm::{Elm, Link};
use crate::pid::{self, Pid};
use crate::profile::CustomPid;
use crate::{ObdError, Result};
use serde::Serialize;
use std::time::Duration;

pub struct Vehicle {
    pub elm: Elm,
    pub supported: Vec<u8>,
    pub vin: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Info {
    pub adapter: String,
    pub protocol: String,
    pub vin: Option<String>,
    pub supported: Vec<String>,
    pub mil: Option<bool>,
    pub dtc_count: Option<u8>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Codes {
    pub confirmed: Vec<Dtc>,
    pub pending: Vec<Dtc>,
    pub permanent: Vec<Dtc>,
}

impl Vehicle {
    pub fn connect(link: &Link) -> Result<(Vehicle, Info)> {
        let mut elm = Elm::open(link, Duration::from_millis(2500))?;
        elm.init()?;
        let mut v = Vehicle { elm, supported: Vec::new(), vin: None };
        let mut maps = Vec::new();
        for base in [0x00u8, 0x20, 0x40] {
            if base != 0 && !v.supported.contains(&base) {
                break;
            }
            match v.elm.request(&format!("01{base:02X}")) {
                Ok(r) => {
                    if let Some(x) = r.into_iter().find(|x| x.len() >= 6 && x[0] == 0x41 && x[1] == base) {
                        maps.push((base, x));
                        v.supported = pid::supported(&maps);
                    }
                }
                Err(e) if base == 0 => return Err(ObdError::Adapter(format!("the car did not answer: {e}"))),
                Err(_) => break,
            }
        }
        let status = v.elm.request("0101").ok().and_then(|r| r.into_iter().find_map(|x| pid::monitor_status(&x)));
        v.vin = v.read_vin().ok();
        let info = Info {
            adapter: v.elm.version.clone(),
            protocol: v.elm.protocol.clone(),
            vin: v.vin.clone(),
            supported: v.supported.iter().filter_map(|p| pid::by_pid(*p)).map(|p| p.key.to_string()).collect(),
            mil: status.map(|s| s.0),
            dtc_count: status.map(|s| s.1),
        };
        Ok((v, info))
    }

    fn can(&self) -> bool {
        let p = self.elm.protocol.to_ascii_uppercase();
        p.contains("15765") || p.contains("CAN")
    }

    pub fn read_vin(&mut self) -> Result<String> {
        let r = self.elm.request("0902")?;
        // CAN: 49 02 01 <17 chars>. Older protocols: several lines of 49 02 <seq> <4 bytes>.
        let mut bytes = Vec::new();
        for x in &r {
            if x.len() > 3 && x[0] == 0x49 && x[1] == 0x02 {
                bytes.extend_from_slice(&x[3..]);
            }
        }
        let vin: String = bytes.into_iter().filter(|b| b.is_ascii_alphanumeric()).map(|b| b as char).collect();
        if vin.len() == 17 {
            Ok(vin)
        } else {
            Err(ObdError::Format(format!("VIN reply had {} characters", vin.len())))
        }
    }

    pub fn read(&mut self, p: &Pid) -> Result<f64> {
        let r = self.elm.request(&format!("01{:02X}", p.pid))?;
        r.iter().find_map(|x| pid::decode(p, x).ok()).ok_or_else(|| ObdError::Format(format!("no usable reply for {}", p.key)))
    }

    pub fn read_custom(&mut self, c: &CustomPid) -> Result<f64> {
        if let Some(h) = &c.header {
            self.elm.cmd(&format!("ATSH{h}"))?;
        }
        let r = self.elm.request(&c.request);
        if c.header.is_some() {
            // Back to the functional (broadcast) header.
            let _ = self.elm.cmd("ATSH7DF");
        }
        r?.iter().find_map(|x| c.decode(x).ok()).ok_or_else(|| ObdError::Format(format!("no usable reply for {}", c.key)))
    }

    fn codes(&mut self, mode: &str, extra: &[(String, String)]) -> Result<Vec<Dtc>> {
        let can = self.can();
        match self.elm.request(mode) {
            Ok(r) => {
                let mut all: Vec<String> = r.iter().flat_map(|x| dtc::parse(x, can)).collect();
                all.dedup();
                Ok(all.iter().map(|c| dtc::describe(c, extra)).collect())
            }
            Err(ObdError::Adapter(e)) if e.contains("NO DATA") => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    pub fn read_codes(&mut self, extra: &[(String, String)]) -> Result<Codes> {
        Ok(Codes { confirmed: self.codes("03", extra)?, pending: self.codes("07", extra)?, permanent: self.codes("0A", extra).unwrap_or_default() })
    }

    /// Mode 04. Only with a person's confirmation, and only at 0 km/h.
    pub fn clear_codes(&mut self, confirmed: bool) -> Result<()> {
        if !confirmed {
            return Err(ObdError::Refused("clearing codes needs confirmation in the app".into()));
        }
        let speed = self.read(pid::by_key("speed").expect("speed pid"))?;
        if speed > 0.0 {
            return Err(ObdError::Refused(format!("the vehicle reports {speed} km/h; codes can only be cleared when stopped")));
        }
        let r = self.elm.request("04")?;
        if r.iter().any(|x| x.first() == Some(&0x44)) {
            Ok(())
        } else {
            Err(ObdError::Adapter("the ECU did not confirm the clear".into()))
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// A fake ELM327 on CAN with RPM 1726, speed `speed`, coolant 83 °C, codes P0171 and P0420.
    pub fn fake_elm(speed: Arc<Mutex<u8>>) -> (String, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let log = Arc::new(Mutex::new(Vec::new()));
        let log2 = log.clone();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut buf = Vec::new();
            let mut b = [0u8; 64];
            let mut cleared = false;
            loop {
                let n = match s.read(&mut b) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                buf.extend_from_slice(&b[..n]);
                while let Some(i) = buf.iter().position(|&c| c == b'\r') {
                    let cmd: String = String::from_utf8_lossy(&buf[..i]).trim().to_uppercase();
                    buf.drain(..=i);
                    log2.lock().unwrap().push(cmd.clone());
                    let sp = *speed.lock().unwrap();
                    let reply = match cmd.as_str() {
                        "ATZ" => "\r\rELM327 v1.5".to_string(),
                        "ATI" => "ELM327 v1.5".into(),
                        "ATDP" => "AUTO, ISO 15765-4 (CAN 11/500)".into(),
                        c if c.starts_with("AT") => "OK".into(),
                        "0100" => "SEARCHING...\r4100BE1FA813".into(),
                        "0120" => "NO DATA".into(),
                        "0101" => format!("4101{}076504", if cleared { "00" } else { "82" }),
                        "010C" => "410C1AF8".into(),
                        "010D" => format!("410D{sp:02X}"),
                        "0105" => "41057B".into(),
                        "0902" => "014\r0:490201314731\r1:4A433534343452\r2:37323532333637".into(),
                        "03" => if cleared { "4300".into() } else { "430201710420".into() },
                        "07" => "NO DATA".into(),
                        "0A" => "NO DATA".into(),
                        "04" => { cleared = true; "44".into() }
                        "221E1C" => "621E1C0500".into(),
                        _ => "?".into(),
                    };
                    let _ = s.write_all(format!("{reply}\r\r>").as_bytes());
                }
            }
        });
        (addr, log)
    }

    #[test]
    fn full_session() {
        let speed = Arc::new(Mutex::new(30u8));
        let (addr, log) = fake_elm(speed.clone());
        let (mut v, info) = Vehicle::connect(&Link::Tcp { addr }).unwrap();
        assert_eq!(info.adapter, "ELM327 v1.5");
        assert!(info.protocol.contains("15765"));
        assert_eq!(info.vin.as_deref(), Some("1G1JC5444R7252367"));
        assert_eq!((info.mil, info.dtc_count), (Some(true), Some(2)));
        assert!(info.supported.contains(&"rpm".to_string()) && info.supported.contains(&"speed".to_string()));
        assert_eq!(v.read(pid::by_key("rpm").unwrap()).unwrap(), 1726.0);
        let codes = v.read_codes(&[]).unwrap();
        assert_eq!(codes.confirmed.iter().map(|d| d.code.as_str()).collect::<Vec<_>>(), ["P0171", "P0420"]);
        assert!(codes.pending.is_empty());
        // Moving: refused, and mode 04 never sent.
        assert!(matches!(v.clear_codes(true), Err(ObdError::Refused(_))));
        assert!(matches!(v.clear_codes(false), Err(ObdError::Refused(_))));
        assert!(!log.lock().unwrap().iter().any(|c| c == "04"));
        *speed.lock().unwrap() = 0;
        v.clear_codes(true).unwrap();
        assert!(v.read_codes(&[]).unwrap().confirmed.is_empty());
        let c = crate::profile::CustomPid { key: "t".into(), name: "t".into(), unit: "".into(), header: Some("7E1".into()), request: "221E1C".into(), formula: "(256*A+B)/16-40".into() };
        assert_eq!(v.read_custom(&c).unwrap(), 40.0);
        let l = log.lock().unwrap();
        assert!(l.iter().any(|c| c == "ATSH7E1") && l.last().map(String::as_str) == Some("ATSH7DF"));
    }
}
