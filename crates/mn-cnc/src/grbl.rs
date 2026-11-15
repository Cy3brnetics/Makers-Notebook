//! GRBL 1.1 protocol: status reports, error/alarm codes, and a streaming
//! sender using character counting (GRBL's 128-byte receive buffer).

use serde::Serialize;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

pub const RX_BUFFER: usize = 127;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Status {
    /// Idle, Run, Hold:0, Jog, Alarm, Door:1, Check, Home, Sleep
    pub state: String,
    pub mpos: Option<[f64; 3]>,
    pub wpos: Option<[f64; 3]>,
    pub feed: Option<f64>,
    pub spindle: Option<f64>,
    /// Planner blocks free, RX bytes free.
    pub buffer: Option<(u32, u32)>,
    pub pins: String,
    pub overrides: Option<[u32; 3]>,
}

fn xyz(s: &str) -> Option<[f64; 3]> {
    let v: Vec<f64> = s.split(',').filter_map(|x| x.parse().ok()).collect();
    (v.len() >= 3).then(|| [v[0], v[1], v[2]])
}

/// Parse `<Idle|MPos:0.000,0.000,0.000|FS:0,0|WCO:…>`. `wco` (work coordinate
/// offset) is remembered between reports, as GRBL only sends it now and then.
pub fn parse_status(line: &str, wco: &mut Option<[f64; 3]>) -> Option<Status> {
    let inner = line.trim().strip_prefix('<')?.strip_suffix('>')?;
    let mut parts = inner.split('|');
    let mut st = Status { state: parts.next()?.to_string(), ..Default::default() };
    for p in parts {
        let (k, v) = p.split_once(':').unwrap_or((p, ""));
        match k {
            "MPos" => st.mpos = xyz(v),
            "WPos" => st.wpos = xyz(v),
            "WCO" => *wco = xyz(v),
            "FS" | "F" => {
                let n: Vec<f64> = v.split(',').filter_map(|x| x.parse().ok()).collect();
                st.feed = n.first().copied();
                st.spindle = n.get(1).copied();
            }
            "Bf" => {
                let n: Vec<u32> = v.split(',').filter_map(|x| x.parse().ok()).collect();
                if n.len() == 2 {
                    st.buffer = Some((n[0], n[1]));
                }
            }
            "Pn" => st.pins = v.to_string(),
            "Ov" => {
                let n: Vec<u32> = v.split(',').filter_map(|x| x.parse().ok()).collect();
                if n.len() == 3 {
                    st.overrides = Some([n[0], n[1], n[2]]);
                }
            }
            _ => {}
        }
    }
    if let (Some(m), Some(w), None) = (st.mpos, *wco, st.wpos) {
        st.wpos = Some([m[0] - w[0], m[1] - w[1], m[2] - w[2]]);
    }
    if let (Some(w), Some(o), None) = (st.wpos, *wco, st.mpos) {
        st.mpos = Some([w[0] + o[0], w[1] + o[1], w[2] + o[2]]);
    }
    Some(st)
}

pub fn error_text(code: u32) -> &'static str {
    match code {
        1 => "G-code words consist of a letter and a value; letter was not found",
        2 => "missing the expected G-code word value or numeric format is not valid",
        3 => "'$' system command was not recognized or supported",
        4 => "negative value received for an expected positive value",
        5 => "homing cycle failure: homing is not enabled via settings",
        6 => "minimum step pulse time must be greater than 3 µs",
        7 => "EEPROM read failed; settings restored to defaults",
        8 => "'$' command cannot be used unless GRBL is idle",
        9 => "G-code commands are locked out during alarm or jog state",
        10 => "soft limits cannot be enabled without homing also enabled",
        11 => "max characters per line exceeded",
        12 => "'$' setting value exceeds the maximum step rate supported",
        13 => "safety door detected as opened and door state initiated",
        14 => "build info or startup line exceeded the EEPROM line length limit",
        15 => "jog target exceeds machine travel",
        16 => "jog command has no '=' or contains prohibited G-code",
        17 => "laser mode requires PWM output",
        20 => "unsupported or invalid G-code command found in block",
        21 => "more than one G-code command from the same modal group found in block",
        22 => "feed rate has not yet been set or is undefined",
        23 => "G-code command in block requires an integer value",
        24 => "more than one G-code command that requires axis words found in block",
        25 => "repeated G-code word found in block",
        26 => "no axis words found in block for a command that requires them",
        27 => "line number value is invalid",
        28 => "G-code command is missing a required value word",
        29 => "G59.x work coordinate systems are not supported",
        30 => "G53 only allowed with G0 and G1 motion modes",
        31 => "axis words found in block when no command or current modal state uses them",
        32 => "G2/G3 arcs require at least one in-plane axis word",
        33 => "motion command target is invalid",
        34 => "arc radius value is invalid",
        35 => "G2/G3 arcs require at least one in-plane offset word",
        36 => "unused value words found in block",
        37 => "G43.1 dynamic tool length offset is not assigned to the configured tool length axis",
        38 => "tool number greater than max supported value",
        _ => "unknown error",
    }
}

pub fn alarm_text(code: u32) -> &'static str {
    match code {
        1 => "hard limit triggered; position lost, re-home",
        2 => "soft limit: target exceeds machine travel",
        3 => "reset while in motion; position may be lost, re-home",
        4 => "probe fail: not in the expected initial state before probing",
        5 => "probe fail: probe did not contact the workpiece",
        6 => "homing fail: the cycle was reset",
        7 => "homing fail: safety door opened during homing",
        8 => "homing fail: pull-off travel failed to clear the limit switch",
        9 => "homing fail: could not find the limit switch",
        10 => "homing fail: second dual-axis limit switch failed to trigger",
        _ => "unknown alarm",
    }
}

/// One line of machine output, classified.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reply {
    Ok,
    Error { code: u32, text: String },
    Alarm { code: u32, text: String },
    Status(Status),
    /// `[PRB:x,y,z:1]`
    Probe { pos: [f64; 3], ok: bool },
    Welcome(String),
    Message(String),
}

pub fn classify(line: &str, wco: &mut Option<[f64; 3]>) -> Reply {
    let l = line.trim();
    if l == "ok" {
        return Reply::Ok;
    }
    if let Some(c) = l.strip_prefix("error:").and_then(|c| c.trim().parse().ok()) {
        return Reply::Error { code: c, text: error_text(c).into() };
    }
    if let Some(c) = l.strip_prefix("ALARM:").and_then(|c| c.trim().parse().ok()) {
        return Reply::Alarm { code: c, text: alarm_text(c).into() };
    }
    if let Some(s) = parse_status(l, wco) {
        return Reply::Status(s);
    }
    if let Some(p) = l.strip_prefix("[PRB:").and_then(|x| x.strip_suffix(']')) {
        let (pos, ok) = p.rsplit_once(':').unwrap_or((p, "0"));
        if let Some(pos) = xyz(pos) {
            return Reply::Probe { pos, ok: ok == "1" };
        }
    }
    if l.starts_with("Grbl ") || l.starts_with("[VER") || l.contains("FluidNC") {
        return Reply::Welcome(l.into());
    }
    Reply::Message(l.into())
}

/// Clean a G-code program for streaming: strip comments and blank lines, uppercase.
pub fn prepare(program: &str) -> Vec<String> {
    program
        .lines()
        .map(|l| {
            let mut out = String::new();
            let mut paren = false;
            for ch in l.chars() {
                match ch {
                    '(' => paren = true,
                    ')' => paren = false,
                    ';' if !paren => break,
                    c if !paren => out.push(c),
                    _ => {}
                }
            }
            out.trim().to_ascii_uppercase()
        })
        .filter(|l| !l.is_empty() && l != "%")
        .collect()
}

/// Character-counting stream state: how many lines may be in GRBL's buffer.
#[derive(Debug, Default)]
pub struct Counter {
    pending: VecDeque<usize>,
}

impl Counter {
    pub fn in_flight(&self) -> usize {
        self.pending.iter().sum()
    }
    /// Can `line` (plus its newline) be sent now?
    pub fn fits(&self, line: &str) -> bool {
        self.in_flight() + line.len() < RX_BUFFER
    }
    pub fn sent(&mut self, line: &str) {
        self.pending.push_back(line.len() + 1);
    }
    /// An `ok` or `error` acknowledges the oldest line.
    pub fn acked(&mut self) {
        self.pending.pop_front();
    }
    pub fn idle(&self) -> bool {
        self.pending.is_empty()
    }
}

trait Io: Read + Write + Send {}
impl<T: Read + Write + Send> Io for T {}

/// A machine connection: line output with the realtime bytes GRBL accepts
/// at any time (`?` status, `!` hold, `~` resume, 0x18 reset, 0x85 jog cancel).
pub struct Machine {
    io: Box<dyn Io>,
    buf: Vec<u8>,
}

impl Machine {
    pub fn open(port: &str, baud: u32) -> std::io::Result<Machine> {
        let p = serialport::new(port, baud).timeout(Duration::from_millis(20)).open().map_err(std::io::Error::other)?;
        Ok(Machine { io: Box::new(p), buf: Vec::new() })
    }
    pub fn on<S: Read + Write + Send + 'static>(s: S) -> Machine {
        Machine { io: Box::new(s), buf: Vec::new() }
    }
    pub fn line(&mut self, l: &str) -> std::io::Result<()> {
        self.io.write_all(format!("{l}\n").as_bytes())?;
        self.io.flush()
    }
    pub fn realtime(&mut self, b: u8) -> std::io::Result<()> {
        self.io.write_all(&[b])?;
        self.io.flush()
    }
    /// Next complete line, waiting up to `wait`.
    pub fn read_line(&mut self, wait: Duration) -> std::io::Result<Option<String>> {
        let end = Instant::now() + wait;
        let mut b = [0u8; 512];
        loop {
            if let Some(i) = self.buf.iter().position(|&c| c == b'\n') {
                let l: Vec<u8> = self.buf.drain(..=i).collect();
                let s = String::from_utf8_lossy(&l).trim().to_string();
                if !s.is_empty() {
                    return Ok(Some(s));
                }
                continue;
            }
            if Instant::now() >= end {
                return Ok(None);
            }
            match self.io.read(&mut b) {
                Ok(0) => return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "machine disconnected")),
                Ok(n) => self.buf.extend_from_slice(&b[..n]),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted) => {}
                Err(e) => return Err(e),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_reports() {
        let mut wco = None;
        let s = parse_status("<Idle|MPos:10.000,5.000,-1.000|FS:0,0|WCO:2.000,1.000,0.000>", &mut wco).unwrap();
        assert_eq!(s.state, "Idle");
        assert_eq!(s.mpos, Some([10.0, 5.0, -1.0]));
        assert_eq!(s.wpos, Some([8.0, 4.0, -1.0]));
        // Later report without WCO uses the remembered one.
        let s = parse_status("<Run|MPos:12.000,5.000,-1.000|FS:500,12000|Bf:15,128|Ov:100,100,100>", &mut wco).unwrap();
        assert_eq!((s.wpos, s.feed, s.spindle, s.buffer), (Some([10.0, 4.0, -1.0]), Some(500.0), Some(12000.0), Some((15, 128))));
        assert!(parse_status("ok", &mut wco).is_none());
    }

    #[test]
    fn replies_and_prepare() {
        let mut w = None;
        assert_eq!(classify("ok", &mut w), Reply::Ok);
        assert!(matches!(classify("error:22", &mut w), Reply::Error { code: 22, .. }));
        assert!(matches!(classify("ALARM:1", &mut w), Reply::Alarm { code: 1, .. }));
        assert_eq!(classify("[PRB:1.000,2.000,-0.125:1]", &mut w), Reply::Probe { pos: [1.0, 2.0, -0.125], ok: true });
        assert!(matches!(classify("Grbl 1.1h ['$' for help]", &mut w), Reply::Welcome(_)));
        assert_eq!(prepare("%\n(header)\nG21 ; mm\n\ng0 x1 (move) y2\nM5\n%"), ["G21", "G0 X1  Y2", "M5"]);
    }

    #[test]
    fn character_counting() {
        let mut c = Counter::default();
        let l = "G1 X10.0000 Y10.0000 F1000"; // 26 chars + newline
        let mut n = 0;
        while c.fits(l) {
            c.sent(l);
            n += 1;
        }
        assert_eq!(n, 4); // 4 × 27 = 108 ≤ 127; a fifth would be 135
        c.acked();
        assert!(c.fits(l));
        assert!(!c.idle());
    }
}
