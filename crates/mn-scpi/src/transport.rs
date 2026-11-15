//! Byte transports and the request/reply loop.

use crate::{Result, ScpiError};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Transport {
    /// USB-serial (CDC-ACM, FTDI, CH340…).
    Serial { port: String, baud: u32 },
    /// Raw socket, usually `<host>:5025`.
    Tcp { addr: String },
    /// Linux `usbtmc` kernel driver character device.
    Usbtmc { path: String },
}

impl Transport {
    pub fn describe(&self) -> String {
        match self {
            Transport::Serial { port, baud } => format!("{port} @ {baud}"),
            Transport::Tcp { addr } => addr.clone(),
            Transport::Usbtmc { path } => path.clone(),
        }
    }
}

trait Io: Read + Write + Send {}
impl<T: Read + Write + Send> Io for T {}

/// An open instrument connection.
pub struct Conn {
    io: Box<dyn Io>,
    usbtmc: bool,
    /// Appended to each command ("\n" for SCPI, "" for Korad).
    pub terminator: String,
    /// Pause after each write (some supplies drop commands sent back to back).
    pub delay: Duration,
    pub timeout: Duration,
    pending: Vec<u8>,
}

impl Conn {
    pub fn open(t: &Transport, timeout: Duration) -> Result<Conn> {
        let (io, usbtmc): (Box<dyn Io>, bool) = match t {
            Transport::Serial { port, baud } => {
                let p = serialport::new(port, *baud).timeout(Duration::from_millis(20)).open()?;
                let _ = p.clear(serialport::ClearBuffer::All);
                (Box::new(p), false)
            }
            Transport::Tcp { addr } => {
                let a = if addr.contains(':') { addr.clone() } else { format!("{addr}:5025") };
                let sock = a.parse().ok().map(|sa| TcpStream::connect_timeout(&sa, timeout)).unwrap_or_else(|| TcpStream::connect(&a))?;
                sock.set_read_timeout(Some(Duration::from_millis(20)))?;
                sock.set_nodelay(true)?;
                (Box::new(sock), false)
            }
            Transport::Usbtmc { path } => (Box::new(std::fs::OpenOptions::new().read(true).write(true).open(path)?), true),
        };
        Ok(Conn { io, usbtmc, terminator: "\n".into(), delay: Duration::ZERO, timeout, pending: Vec::new() })
    }

    /// Wrap any stream (tests).
    pub fn from_stream<S: Read + Write + Send + 'static>(s: S, timeout: Duration) -> Conn {
        Conn { io: Box::new(s), usbtmc: false, terminator: "\n".into(), delay: Duration::ZERO, timeout, pending: Vec::new() }
    }

    pub fn write(&mut self, cmd: &str) -> Result<()> {
        let line = format!("{}{}", cmd.trim_end(), self.terminator);
        self.io.write_all(line.as_bytes())?;
        self.io.flush()?;
        if !self.delay.is_zero() {
            std::thread::sleep(self.delay);
        }
        Ok(())
    }

    /// Send a query and return the reply without its line ending.
    pub fn query(&mut self, cmd: &str) -> Result<String> {
        self.pending.clear();
        self.write(cmd)?;
        self.read_reply(cmd)
    }

    /// Send a query whose reply is an IEEE 488.2 definite-length block
    /// (`#<n><len><bytes>`), e.g. an oscilloscope waveform. Returns the bytes.
    pub fn query_block(&mut self, cmd: &str, max: usize) -> Result<Vec<u8>> {
        self.pending.clear();
        self.write(cmd)?;
        let start = Instant::now();
        let mut buf = [0u8; 4096];
        loop {
            // Header complete?
            if let Some(h) = self.pending.iter().position(|&b| b == b'#') {
                if self.pending.len() > h + 1 {
                    let n = (self.pending[h + 1] as char).to_digit(10).ok_or_else(|| ScpiError::Profile("bad block header".into()))? as usize;
                    if n == 0 {
                        return Err(ScpiError::Profile("indefinite-length blocks are not supported".into()));
                    }
                    if self.pending.len() >= h + 2 + n {
                        let len: usize = std::str::from_utf8(&self.pending[h + 2..h + 2 + n]).ok().and_then(|t| t.parse().ok()).ok_or_else(|| ScpiError::Profile("bad block length".into()))?;
                        if len > max {
                            return Err(ScpiError::Refused(format!("block of {len} bytes (limit {max})")));
                        }
                        let body = h + 2 + n;
                        if self.pending.len() >= body + len {
                            let data = self.pending[body..body + len].to_vec();
                            // Drop the block and a trailing line end.
                            self.pending.drain(..(body + len));
                            if self.pending.first() == Some(&b'\n') {
                                self.pending.remove(0);
                            }
                            return Ok(data);
                        }
                    }
                }
            }
            if start.elapsed() > self.timeout * 4 {
                return Err(ScpiError::Timeout(cmd.to_string(), (self.timeout * 4).as_millis() as u64));
            }
            match self.io.read(&mut buf) {
                Ok(0) if self.usbtmc => std::thread::sleep(Duration::from_millis(5)),
                Ok(0) => return Err(ScpiError::Io(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "instrument closed the connection"))),
                Ok(n) => self.pending.extend_from_slice(&buf[..n]),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted) => {}
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn read_reply(&mut self, cmd: &str) -> Result<String> {
        let start = Instant::now();
        let mut last_byte: Option<Instant> = None;
        let mut buf = [0u8; 512];
        // With a terminator the reply ends at '\n'. Without one (Korad), or on
        // USBTMC (one read is one message), it ends when the device goes quiet.
        let quiet = Duration::from_millis(80);
        loop {
            if let Some(i) = self.pending.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.pending.drain(..=i).collect();
                return Ok(String::from_utf8_lossy(&line).trim().to_string());
            }
            if (self.terminator.is_empty() || self.usbtmc) && last_byte.is_some_and(|t| t.elapsed() >= quiet) {
                let line = std::mem::take(&mut self.pending);
                return Ok(String::from_utf8_lossy(&line).trim().to_string());
            }
            if start.elapsed() > self.timeout {
                return Err(ScpiError::Timeout(cmd.to_string(), self.timeout.as_millis() as u64));
            }
            match self.io.read(&mut buf) {
                Ok(0) if self.usbtmc => std::thread::sleep(Duration::from_millis(5)),
                Ok(0) => return Err(ScpiError::Io(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "instrument closed the connection"))),
                Ok(n) => {
                    self.pending.extend_from_slice(&buf[..n]);
                    last_byte = Some(Instant::now());
                }
                Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted) => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
}
