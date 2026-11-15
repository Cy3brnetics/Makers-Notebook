//! ELM327 command loop: write a command, read until the `>` prompt.

use crate::{hex_bytes, ObdError, Result};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Link {
    Serial { port: String, baud: u32 },
    /// Wi-Fi adapters: usually `192.168.0.10:35000`.
    Tcp { addr: String },
}

trait Io: Read + Write + Send {}
impl<T: Read + Write + Send> Io for T {}

pub struct Elm {
    io: Box<dyn Io>,
    pub timeout: Duration,
    /// `ATI` reply, e.g. "ELM327 v1.5".
    pub version: String,
    /// `ATDP` reply after the first request, e.g. "AUTO, ISO 15765-4 (CAN 11/500)".
    pub protocol: String,
}

/// Replies that mean "the request failed" rather than data.
const ERRORS: [&str; 9] = ["NO DATA", "UNABLE TO CONNECT", "CAN ERROR", "BUS ERROR", "BUS BUSY", "FB ERROR", "DATA ERROR", "STOPPED", "ERROR"];

impl Elm {
    pub fn open(link: &Link, timeout: Duration) -> Result<Elm> {
        let io: Box<dyn Io> = match link {
            Link::Serial { port, baud } => {
                let p = serialport::new(port, *baud).timeout(Duration::from_millis(20)).open()?;
                let _ = p.clear(serialport::ClearBuffer::All);
                Box::new(p)
            }
            Link::Tcp { addr } => {
                let a = if addr.contains(':') { addr.clone() } else { format!("{addr}:35000") };
                let s = match a.parse() {
                    Ok(sa) => TcpStream::connect_timeout(&sa, timeout)?,
                    Err(_) => TcpStream::connect(&a)?,
                };
                s.set_read_timeout(Some(Duration::from_millis(20)))?;
                s.set_nodelay(true)?;
                Box::new(s)
            }
        };
        Ok(Self::from_stream_boxed(io, timeout))
    }

    pub fn from_stream<S: Read + Write + Send + 'static>(s: S, timeout: Duration) -> Elm {
        Self::from_stream_boxed(Box::new(s), timeout)
    }

    fn from_stream_boxed(io: Box<dyn Io>, timeout: Duration) -> Elm {
        Elm { io, timeout, version: String::new(), protocol: String::new() }
    }

    /// Send one command; return the reply lines (echo, blanks and "SEARCHING..." removed).
    pub fn cmd(&mut self, c: &str) -> Result<Vec<String>> {
        self.io.write_all(format!("{c}\r").as_bytes())?;
        self.io.flush()?;
        let start = Instant::now();
        let mut buf = [0u8; 512];
        let mut got: Vec<u8> = Vec::new();
        loop {
            if got.contains(&b'>') {
                break;
            }
            if start.elapsed() > self.timeout {
                return Err(ObdError::Timeout(self.timeout.as_millis() as u64));
            }
            match self.io.read(&mut buf) {
                Ok(0) => return Err(ObdError::Adapter("the adapter closed the connection".into())),
                Ok(n) => got.extend_from_slice(&buf[..n]),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted) => {}
                Err(e) => return Err(e.into()),
            }
        }
        let text = String::from_utf8_lossy(&got);
        let lines: Vec<String> = text
            .split(['\r', '\n', '>'])
            .map(|l| l.trim().trim_start_matches('\0').to_string())
            .filter(|l| !l.is_empty() && l != c && !l.starts_with("SEARCHING"))
            .collect();
        Ok(lines)
    }

    /// The usual init: reset, echo/linefeeds/spaces/headers off, adaptive timing, auto protocol.
    pub fn init(&mut self) -> Result<()> {
        let saved = self.timeout;
        self.timeout = saved.max(Duration::from_secs(3));
        let reset = self.cmd("ATZ");
        self.timeout = saved;
        let reset = reset?;
        self.version = reset.iter().find(|l| l.to_ascii_uppercase().contains("ELM") || l.to_ascii_uppercase().contains("STN")).cloned().unwrap_or_default();
        for c in ["ATE0", "ATL0", "ATS0", "ATH0", "ATAT1", "ATSP0"] {
            // Budget clones reply "?" to some of these; carry on.
            let _ = self.cmd(c);
        }
        if self.version.is_empty() {
            self.version = self.cmd("ATI").ok().and_then(|l| l.into_iter().next()).unwrap_or_default();
        }
        if self.version.is_empty() {
            return Err(ObdError::Adapter("no ELM327 banner in reply to ATZ/ATI".into()));
        }
        Ok(())
    }

    /// A diagnostic request (`"010C"`, `"03"`). Returns the data bytes of each
    /// responding ECU, with multi-frame CAN replies joined.
    pub fn request(&mut self, req: &str) -> Result<Vec<Vec<u8>>> {
        let saved = self.timeout;
        // The first request triggers protocol search, which can take seconds.
        if self.protocol.is_empty() {
            self.timeout = saved.max(Duration::from_secs(8));
        }
        let lines = self.cmd(req);
        self.timeout = saved;
        let lines = lines?;
        if self.protocol.is_empty() {
            self.protocol = self.cmd("ATDP").ok().and_then(|l| l.into_iter().next()).unwrap_or_default();
        }
        if let Some(e) = lines.iter().find(|l| ERRORS.iter().any(|x| l.to_ascii_uppercase().contains(x)) || l.as_str() == "?") {
            return Err(ObdError::Adapter(e.clone()));
        }
        Ok(parse_reply(&lines))
    }
}

/// Join an ELM reply into one byte string per ECU. Handles single-frame lines
/// (`410C1AF8`) and ISO-TP multi-frame CAN output (`014` length line, then
/// `0:490201…`, `1:…`).
pub fn parse_reply(lines: &[String]) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    let mut multi: Option<(usize, Vec<u8>)> = None;
    for l in lines {
        let l = l.replace(' ', "");
        if let Some((idx, rest)) = l.split_once(':') {
            if idx.len() <= 2 && idx.chars().all(|c| c.is_ascii_hexdigit()) {
                if let (Some((_, buf)), Some(b)) = (multi.as_mut(), hex_bytes(rest)) {
                    buf.extend(b);
                }
                continue;
            }
        }
        if l.len() == 3 && l.chars().all(|c| c.is_ascii_hexdigit()) {
            if let Some((n, mut b)) = multi.take() {
                b.truncate(n);
                out.push(b);
            }
            multi = Some((usize::from_str_radix(&l, 16).unwrap_or(0), Vec::new()));
            continue;
        }
        if let Some(b) = hex_bytes(&l) {
            out.push(b);
        }
    }
    if let Some((n, mut b)) = multi {
        b.truncate(n);
        out.push(b);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_and_multi_frame() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(parse_reply(&l(&["410C1AF8"])), vec![vec![0x41, 0x0c, 0x1a, 0xf8]]);
        assert_eq!(parse_reply(&l(&["41 0D 32", "41 0D 33"])), vec![vec![0x41, 0x0d, 0x32], vec![0x41, 0x0d, 0x33]]);
        let vin = parse_reply(&l(&["014", "0:490201314731", "1:4A433534343452", "2:37323532333637"]));
        assert_eq!(vin.len(), 1);
        assert_eq!(vin[0].len(), 20);
        assert_eq!(&vin[0][..3], &[0x49, 0x02, 0x01]);
        assert_eq!(String::from_utf8_lossy(&vin[0][3..]), "1G1JC5444R7252367");
    }
}
