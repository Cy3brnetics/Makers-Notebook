//! Docker's multiplexed stdout/stderr stream (8-byte frame headers:
//! stream type, three zero bytes, big-endian length) and a line splitter
//! that keeps partial lines per stream and parses log timestamps.

use crate::error::{Result, SquirrelError};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamKind {
    Stdin,
    Stdout,
    Stderr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub stream: StreamKind,
    pub data: Vec<u8>,
}

pub struct MuxDecoder {
    buf: Vec<u8>,
    max_frame: usize,
}

impl MuxDecoder {
    pub fn new(max_frame: usize) -> Self {
        MuxDecoder { buf: Vec::new(), max_frame }
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<Frame>> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        loop {
            if self.buf.len() < 8 {
                return Ok(out);
            }
            let stream = match self.buf[0] {
                0 => StreamKind::Stdin,
                1 => StreamKind::Stdout,
                // 3 is the engine's "system error" stream; show it with stderr.
                2 | 3 => StreamKind::Stderr,
                t => return Err(SquirrelError::Protocol(format!("unknown stream type {t} in a multiplexed stream"))),
            };
            let len = u32::from_be_bytes([self.buf[4], self.buf[5], self.buf[6], self.buf[7]]) as usize;
            if len > self.max_frame {
                return Err(SquirrelError::TooLarge { what: "log frame".into(), limit: self.max_frame });
            }
            if self.buf.len() < 8 + len {
                return Ok(out);
            }
            let data = self.buf[8..8 + len].to_vec();
            self.buf.drain(..8 + len);
            out.push(Frame { stream, data });
        }
    }

    pub fn is_idle(&self) -> bool {
        self.buf.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LogLine {
    pub stream: StreamKind,
    /// The engine's timestamp text (RFC 3339 with nanoseconds).
    pub ts: Option<String>,
    pub ts_ms: Option<i64>,
    pub text: String,
    /// The line was longer than the cap and was cut.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

pub struct LineSplitter {
    timestamps: bool,
    max_line: usize,
    partial: [Vec<u8>; 3],
    skipping: [bool; 3],
}

fn idx(s: StreamKind) -> usize {
    match s {
        StreamKind::Stdin => 0,
        StreamKind::Stdout => 1,
        StreamKind::Stderr => 2,
    }
}

const KINDS: [StreamKind; 3] = [StreamKind::Stdin, StreamKind::Stdout, StreamKind::Stderr];

impl LineSplitter {
    pub fn new(timestamps: bool, max_line: usize) -> Self {
        LineSplitter { timestamps, max_line: max_line.max(1), partial: Default::default(), skipping: [false; 3] }
    }

    fn make(&self, stream: StreamKind, raw: &[u8], truncated: bool) -> LogLine {
        let mut s = String::from_utf8_lossy(raw).into_owned();
        if s.ends_with('\r') {
            s.pop();
        }
        if self.timestamps {
            if let Some((ts, rest)) = s.split_once(' ') {
                if let Some(ms) = crate::time::parse_rfc3339_ms(ts) {
                    return LogLine { stream, ts: Some(ts.to_string()), ts_ms: Some(ms), text: rest.to_string(), truncated };
                }
            }
        }
        LogLine { stream, ts: None, ts_ms: None, text: s, truncated }
    }

    pub fn push(&mut self, stream: StreamKind, bytes: &[u8]) -> Vec<LogLine> {
        let i = idx(stream);
        let mut out = Vec::new();
        for &b in bytes {
            if b == b'\n' {
                if self.skipping[i] {
                    self.skipping[i] = false;
                } else {
                    let raw = std::mem::take(&mut self.partial[i]);
                    out.push(self.make(stream, &raw, false));
                }
                continue;
            }
            if self.skipping[i] {
                continue;
            }
            self.partial[i].push(b);
            if self.partial[i].len() >= self.max_line {
                let raw = std::mem::take(&mut self.partial[i]);
                out.push(self.make(stream, &raw, true));
                self.skipping[i] = true;
            }
        }
        out
    }

    /// Lines left without a final newline.
    pub fn finish(&mut self) -> Vec<LogLine> {
        let mut out = Vec::new();
        for k in KINDS {
            let i = idx(k);
            if !self.partial[i].is_empty() {
                let raw = std::mem::take(&mut self.partial[i]);
                out.push(self.make(k, &raw, false));
            }
            self.skipping[i] = false;
        }
        out
    }
}
