//! Serial monitor (Phase 10 subset shipped in v0.1): port discovery, a
//! threaded monitor session with line framing, the Arduino-plotter line
//! parser, a CSV logger and the smart upload handoff.
//!
//! Spec: `roadmap-detailed.md` §3.14 and §3.9 (smart handoff). Sigrok,
//! SCPI and BLE are later phases.

use serde::Serialize;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub use serialport::SerialPort;

#[derive(Debug, thiserror::Error)]
pub enum SerialError {
    #[error("serial: {0}")]
    Port(#[from] serialport::Error),
    #[error("io: {0}")]
    Io(#[from] io::Error),
    #[error("port {0} did not come back within {1:?}")]
    ReconnectTimeout(String, Duration),
    #[error("no session is open")]
    NotOpen,
    #[error("the serial monitor holds {0}: disconnect it first, or turn on \"Release port for upload\" in Settings")]
    PortBusy(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PortInfo {
    pub name: String,
    pub kind: &'static str,
    pub vid: Option<u16>,
    pub pid: Option<u16>,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
    pub serial_number: Option<String>,
}

pub fn list_ports() -> Result<Vec<PortInfo>, SerialError> {
    let mut out: Vec<PortInfo> = serialport::available_ports()?
        .into_iter()
        .map(|p| {
            let mut info = PortInfo {
                name: p.port_name,
                kind: "unknown",
                vid: None,
                pid: None,
                manufacturer: None,
                product: None,
                serial_number: None,
            };
            match p.port_type {
                serialport::SerialPortType::UsbPort(u) => {
                    info.kind = "usb";
                    info.vid = Some(u.vid);
                    info.pid = Some(u.pid);
                    info.manufacturer = u.manufacturer;
                    info.product = u.product;
                    info.serial_number = u.serial_number;
                }
                serialport::SerialPortType::BluetoothPort => info.kind = "bluetooth",
                serialport::SerialPortType::PciPort => info.kind = "pci",
                serialport::SerialPortType::Unknown => {}
            }
            info
        })
        .collect();
    // USB devices first: they are almost always the board the user wants.
    out.sort_by_key(|p| (p.kind != "usb", p.name.clone()));
    Ok(out)
}

/// Splits a byte stream into lines. Accepts `\n`, `\r\n` and bare `\r`.
/// A partial line is flushed after `max_len` bytes so binary noise cannot
/// grow the buffer without bound.
#[derive(Debug)]
pub struct LineFramer {
    buf: Vec<u8>,
    max_len: usize,
    last_cr: bool,
}

impl LineFramer {
    pub fn new(max_len: usize) -> Self {
        Self { buf: Vec::new(), max_len, last_cr: false }
    }

    pub fn push(&mut self, data: &[u8]) -> Vec<String> {
        let mut lines = Vec::new();
        for &b in data {
            match b {
                b'\n' if self.last_cr => self.last_cr = false,
                b'\n' | b'\r' => {
                    self.last_cr = b == b'\r';
                    lines.push(String::from_utf8_lossy(&self.buf).into_owned());
                    self.buf.clear();
                }
                _ => {
                    self.last_cr = false;
                    self.buf.push(b);
                    if self.buf.len() >= self.max_len {
                        lines.push(String::from_utf8_lossy(&self.buf).into_owned());
                        self.buf.clear();
                    }
                }
            }
        }
        lines
    }

    pub fn pending(&self) -> &[u8] {
        &self.buf
    }
}

/// One value from a plotter line. `label` is `None` for unlabeled columns.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlotValue {
    pub label: Option<String>,
    pub value: f64,
}

/// Parse a line in the Arduino Serial Plotter format: values separated by
/// spaces, tabs or commas, each optionally labeled as `label:value`.
/// Returns an empty vector for lines that are not plot data.
pub fn parse_plot_line(line: &str) -> Vec<PlotValue> {
    let mut out = Vec::new();
    for tok in line.split([',', '\t', ' ']).filter(|t| !t.is_empty()) {
        let (label, num) = match tok.rsplit_once(':') {
            Some((l, n)) if !l.is_empty() => (Some(l.to_owned()), n),
            _ => (None, tok),
        };
        match num.parse::<f64>() {
            Ok(v) if v.is_finite() => out.push(PlotValue { label, value: v }),
            // One non-numeric token means this is a text line, not data.
            _ => return Vec::new(),
        }
    }
    out
}

/// Appends plotter samples to a CSV file. The header is written from the
/// first sample; later samples with new labels extend the row without
/// rewriting the header (columns are matched by position for unlabeled data).
pub struct CsvLogger<W: Write> {
    out: W,
    header_written: bool,
    start: Instant,
}

impl<W: Write> CsvLogger<W> {
    pub fn new(out: W) -> Self {
        Self { out, header_written: false, start: Instant::now() }
    }

    pub fn log(&mut self, values: &[PlotValue]) -> io::Result<()> {
        if values.is_empty() {
            return Ok(());
        }
        if !self.header_written {
            let cols: Vec<String> = values
                .iter()
                .enumerate()
                .map(|(i, v)| csv_field(v.label.clone().unwrap_or_else(|| format!("value{}", i + 1))))
                .collect();
            writeln!(self.out, "unix_ms,elapsed_ms,{}", cols.join(","))?;
            self.header_written = true;
        }
        let unix_ms = unix_ms();
        let row: Vec<String> = values.iter().map(|v| v.value.to_string()).collect();
        writeln!(self.out, "{unix_ms},{},{}", self.start.elapsed().as_millis(), row.join(","))
    }

    pub fn into_inner(self) -> W {
        self.out
    }
}

fn unix_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Baud rates tried by [`auto_baud`], most common first.
pub const AUTO_BAUDS: [u32; 9] = [115200, 9600, 57600, 38400, 19200, 74880, 230400, 250000, 4800];

/// How much `bytes` looks like text sent at the right baud rate: the share of
/// printable ASCII, tab, CR and LF, minus a penalty for NUL and 0xFF (which
/// show up a lot at the wrong rate), plus a small bonus for line breaks.
/// 0.0 means nothing received.
pub fn text_score(bytes: &[u8]) -> f64 {
    if bytes.is_empty() {
        return 0.0;
    }
    let n = bytes.len() as f64;
    let good = bytes.iter().filter(|&&b| (0x20..0x7f).contains(&b) || b == b'\n' || b == b'\r' || b == b'\t').count() as f64;
    let junk = bytes.iter().filter(|&&b| b == 0 || b == 0xff).count() as f64;
    let breaks = bytes.iter().any(|&b| b == b'\n' || b == b'\r');
    (good - junk) / n + if breaks { 0.05 } else { 0.0 }
}

/// One rate tried by [`auto_baud`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BaudTry {
    pub baud: u32,
    pub bytes: usize,
    pub score: f64,
}

/// Listen on `port` at each rate for `dwell` and return the tries, best first.
/// Only listens: nothing is written and DTR is left as the driver sets it
/// (opening may reset an Arduino, which conveniently makes it print its boot
/// output again). A rate wins only with at least 8 bytes and a score of 0.9.
pub fn auto_baud(port: &str, rates: &[u32], dwell: Duration) -> Result<(Option<u32>, Vec<BaudTry>), SerialError> {
    let mut tries = Vec::new();
    for &baud in rates {
        let mut p = serialport::new(port, baud).timeout(Duration::from_millis(50)).open()?;
        let _ = p.clear(serialport::ClearBuffer::Input);
        let mut got = Vec::new();
        let end = Instant::now() + dwell;
        let mut buf = [0u8; 512];
        while Instant::now() < end && got.len() < 4096 {
            match p.read(&mut buf) {
                Ok(n) => got.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::TimedOut => {}
                Err(e) => return Err(e.into()),
            }
        }
        tries.push(BaudTry { baud, bytes: got.len(), score: text_score(&got) });
    }
    tries.sort_by(|a, b| b.score.total_cmp(&a.score).then(b.bytes.cmp(&a.bytes)));
    let best = tries.first().filter(|t| t.bytes >= 8 && t.score >= 0.9).map(|t| t.baud);
    Ok((best, tries))
}

fn csv_field(s: String) -> String {
    if s.contains([',', '"', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SerialEvent {
    /// `t` is the arrival time in Unix milliseconds (taken when the line
    /// break was read).
    Line { text: String, plot: Vec<PlotValue>, t: u64 },
    Disconnected { reason: String },
}

/// How long a fresh session discards input (see `Session::start`).
const SETTLE: Duration = Duration::from_millis(100);

pub type EventSink = Arc<dyn Fn(SerialEvent) + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionParams {
    pub port: String,
    pub baud: u32,
}

/// An open monitor connection. Dropping it closes the port.
pub struct Session {
    params: SessionParams,
    writer: Box<dyn SerialPort>,
    stop: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
}

impl Session {
    pub fn open(params: SessionParams, sink: EventSink) -> Result<Self, SerialError> {
        let port = serialport::new(&params.port, params.baud)
            .timeout(Duration::from_millis(50))
            .open()?;
        // Drop bytes the kernel buffered before we opened (for example output
        // from before the DTR reset), so the monitor starts with fresh data.
        let _ = port.clear(serialport::ClearBuffer::Input);
        // The flush (or the open itself) can land mid-line; skip that fragment.
        Self::start(params, port, sink, true)
    }

    /// Start a session on an already-open port (used by tests with a pty pair).
    pub fn from_port(
        params: SessionParams,
        port: Box<dyn SerialPort>,
        sink: EventSink,
    ) -> Result<Self, SerialError> {
        Self::start(params, port, sink, false)
    }

    fn start(
        params: SessionParams,
        port: Box<dyn SerialPort>,
        sink: EventSink,
        skip_first_partial: bool,
    ) -> Result<Self, SerialError> {
        let mut rx = port.try_clone()?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_r = stop.clone();
        let reader = thread::Builder::new()
            .name(format!("serial-{}", params.port))
            .spawn(move || {
                let mut framer = LineFramer::new(4096);
                let mut buf = [0u8; 1024];
                // After a fresh open, USB-serial bridges (e.g. the Uno's 16U2)
                // replay output buffered before the open, starting mid-line.
                // Drop everything for a short settle window. If what was
                // dropped ended mid-line, also drop up to the next line break.
                // If nothing was dropped (a quiet device) or it ended on a
                // break, the next byte starts a fresh line.
                let settle_until = Instant::now() + SETTLE;
                let mut settling = skip_first_partial;
                let mut mid_line = false;
                let mut eat_lf = false;
                while !stop_r.load(Ordering::Relaxed) {
                    match rx.read(&mut buf) {
                        Ok(0) => {}
                        Ok(n) => {
                            let mut data = &buf[..n];
                            if settling {
                                if Instant::now() < settle_until {
                                    let last = data[n - 1];
                                    mid_line = last != b'\n' && last != b'\r';
                                    eat_lf = last == b'\r';
                                    continue;
                                }
                                settling = false;
                            }
                            if mid_line {
                                match data.iter().position(|&b| b == b'\n' || b == b'\r') {
                                    Some(i) => {
                                        mid_line = false;
                                        eat_lf = data[i] == b'\r';
                                        data = &data[i + 1..];
                                    }
                                    None => continue,
                                }
                            }
                            if eat_lf && !data.is_empty() {
                                eat_lf = false;
                                if data[0] == b'\n' {
                                    data = &data[1..];
                                }
                            }
                            for text in framer.push(data) {
                                let plot = parse_plot_line(&text);
                                sink(SerialEvent::Line { text, plot, t: unix_ms() });
                            }
                        }
                        Err(e) if e.kind() == io::ErrorKind::TimedOut => {}
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        Err(e) => {
                            if !stop_r.load(Ordering::Relaxed) {
                                sink(SerialEvent::Disconnected { reason: e.to_string() });
                            }
                            break;
                        }
                    }
                }
            })?;
        Ok(Self { params, writer: port, stop, reader: Some(reader) })
    }

    pub fn params(&self) -> &SessionParams {
        &self.params
    }

    pub fn write(&mut self, data: &[u8]) -> Result<(), SerialError> {
        self.writer.write_all(data)?;
        self.writer.flush()?;
        Ok(())
    }

    /// Pulse DTR low then high: resets most Arduino boards.
    pub fn reset_board(&mut self) -> Result<(), SerialError> {
        self.writer.write_data_terminal_ready(false)?;
        thread::sleep(Duration::from_millis(100));
        self.writer.write_data_terminal_ready(true)?;
        Ok(())
    }

    /// Set the DTR and/or RTS lines (None leaves a line as it is).
    pub fn set_lines(&mut self, dtr: Option<bool>, rts: Option<bool>) -> Result<(), SerialError> {
        if let Some(v) = dtr {
            self.writer.write_data_terminal_ready(v)?;
        }
        if let Some(v) = rts {
            self.writer.write_request_to_send(v)?;
        }
        Ok(())
    }

    pub fn close(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.reader.take() {
            let _ = h.join();
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// What to do with the monitor before an upload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handoff {
    /// The monitor is closed or on another port.
    NotHeld,
    /// Close it now and reopen it after the upload.
    Release,
    /// Auto handoff is off: refuse the upload.
    Refuse,
}

/// Decide the handoff from the port the monitor holds (if any), the upload
/// port (`None` when the toolchain picks it) and the `auto_handoff` setting.
pub fn handoff_decision(held: Option<&str>, upload: Option<&str>, auto: bool) -> Handoff {
    let Some(held) = held else { return Handoff::NotHeld };
    if upload.is_some_and(|u| u != held) {
        return Handoff::NotHeld;
    }
    if auto { Handoff::Release } else { Handoff::Refuse }
}

/// Owns at most one monitor session and implements the smart handoff:
/// release the port before an upload, then reconnect when the board
/// re-enumerates.
pub struct SerialManager {
    session: Mutex<Option<Session>>,
    sink: EventSink,
}

impl SerialManager {
    pub fn new(sink: EventSink) -> Self {
        Self { session: Mutex::new(None), sink }
    }

    pub fn open(&self, params: SessionParams) -> Result<(), SerialError> {
        let mut slot = self.session.lock().unwrap();
        if let Some(old) = slot.take() {
            old.close();
        }
        *slot = Some(Session::open(params, self.sink.clone())?);
        Ok(())
    }

    pub fn close(&self) -> Option<SessionParams> {
        self.session.lock().unwrap().take().map(|s| {
            let p = s.params().clone();
            s.close();
            p
        })
    }

    pub fn current(&self) -> Option<SessionParams> {
        self.session.lock().unwrap().as_ref().map(|s| s.params().clone())
    }

    pub fn write(&self, data: &[u8]) -> Result<(), SerialError> {
        self.session.lock().unwrap().as_mut().ok_or(SerialError::NotOpen)?.write(data)
    }

    pub fn reset_board(&self) -> Result<(), SerialError> {
        self.session.lock().unwrap().as_mut().ok_or(SerialError::NotOpen)?.reset_board()
    }

    pub fn set_lines(&self, dtr: Option<bool>, rts: Option<bool>) -> Result<(), SerialError> {
        self.session.lock().unwrap().as_mut().ok_or(SerialError::NotOpen)?.set_lines(dtr, rts)
    }

    /// Release `port` if the monitor holds it. Returns what to resume.
    pub fn release_for_upload(&self, port: &str) -> Option<SessionParams> {
        let mut slot = self.session.lock().unwrap();
        if slot.as_ref().is_some_and(|s| s.params().port == port) {
            slot.take().map(|s| {
                let p = s.params().clone();
                s.close();
                p
            })
        } else {
            None
        }
    }

    /// Get the monitor out of an upload's way. With `auto` on, a monitor on
    /// the upload port is released and returned for `resume`; with it off,
    /// the upload is refused instead. `port: None` means the toolchain picks
    /// the port itself, so any open monitor counts as in the way.
    pub fn prepare_upload(&self, port: Option<&str>, auto: bool) -> Result<Option<SessionParams>, SerialError> {
        let mut slot = self.session.lock().unwrap();
        let held = slot.as_ref().map(|s| s.params().port.clone());
        match handoff_decision(held.as_deref(), port, auto) {
            Handoff::NotHeld => Ok(None),
            Handoff::Refuse => Err(SerialError::PortBusy(held.unwrap_or_default())),
            Handoff::Release => Ok(slot.take().map(|s| {
                let p = s.params().clone();
                s.close();
                p
            })),
        }
    }

    /// Reopen after an upload, retrying while the board re-enumerates.
    pub fn resume(&self, params: SessionParams, timeout: Duration) -> Result<(), SerialError> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.open(params.clone()) {
                Ok(()) => return Ok(()),
                Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(150)),
                Err(_) => return Err(SerialError::ReconnectTimeout(params.port, timeout)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_releases_or_refuses_only_when_the_monitor_is_in_the_way() {
        use Handoff::*;
        assert_eq!(handoff_decision(None, Some("/dev/ttyUSB0"), false), NotHeld);
        assert_eq!(handoff_decision(Some("/dev/ttyUSB1"), Some("/dev/ttyUSB0"), false), NotHeld);
        assert_eq!(handoff_decision(Some("/dev/ttyUSB0"), Some("/dev/ttyUSB0"), true), Release);
        assert_eq!(handoff_decision(Some("/dev/ttyUSB0"), Some("/dev/ttyUSB0"), false), Refuse);
        // The toolchain picks the port: any open monitor may be it.
        assert_eq!(handoff_decision(Some("/dev/ttyUSB0"), None, true), Release);
        assert_eq!(handoff_decision(Some("/dev/ttyUSB0"), None, false), Refuse);
        let m = SerialManager::new(Arc::new(|_| {}));
        assert!(m.prepare_upload(Some("/dev/ttyUSB0"), false).unwrap().is_none());
    }

    #[test]
    fn text_score_prefers_the_right_baud() {
        assert_eq!(text_score(b""), 0.0);
        assert!(text_score(b"Temp: 21.5 C\r\nTemp: 21.6 C\r\n") > 1.0);
        // What 115200-baud text looks like when read at 9600.
        assert!(text_score(&[0x00, 0xf8, 0x80, 0x00, 0xfe, 0x78, 0x00, 0xe0, 0xff]) < 0.2);
        assert!(text_score(b"ok\x80\x81\x82\x83") < 0.9);
    }

    #[test]
    fn framer_handles_all_line_endings_and_splits() {
        let mut f = LineFramer::new(1024);
        assert_eq!(f.push(b"a\r"), ["a"]);
        assert!(f.push(b"\nb").is_empty(), "CRLF split across reads is one break");
        assert_eq!(f.push(b"\nc\rd\r\n"), ["b", "c", "d"]);
        assert!(f.pending().is_empty());
        let mut f = LineFramer::new(4);
        assert_eq!(f.push(b"abcdef"), ["abcd"]);
        assert_eq!(f.pending(), b"ef");
    }

    #[test]
    fn plot_parser_matches_arduino_formats() {
        let v = parse_plot_line("1.5 2\t-3,4e2");
        assert_eq!(v.iter().map(|p| p.value).collect::<Vec<_>>(), [1.5, 2.0, -3.0, 400.0]);
        let v = parse_plot_line("temp:21.5,hum:40");
        assert_eq!(v[0].label.as_deref(), Some("temp"));
        assert_eq!(v[1].value, 40.0);
        assert!(parse_plot_line("Booting v1.2...").is_empty());
        assert!(parse_plot_line("").is_empty());
        assert!(parse_plot_line("x:nan").is_empty());
    }

    #[test]
    fn csv_logger_writes_header_once() {
        let mut log = CsvLogger::new(Vec::new());
        log.log(&parse_plot_line("a:1,2,c:3")).unwrap();
        log.log(&parse_plot_line("a:2,b:5,c:6")).unwrap();
        log.log(&[]).unwrap();
        let text = String::from_utf8(log.into_inner()).unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], "unix_ms,elapsed_ms,a,value2,c");
        assert!(lines[2].ends_with(",2,5,6"));
    }

    #[cfg(unix)]
    #[test]
    fn auto_baud_listens_and_ranks() {
        use serialport::TTYPort;
        let (mut host, device) = TTYPort::pair().expect("pty pair");
        let name = device.name().expect("pty name");
        let stop = Arc::new(AtomicBool::new(false));
        let s2 = stop.clone();
        let talker = thread::spawn(move || {
            while !s2.load(Ordering::Relaxed) {
                let _ = host.write_all(b"t:21.5\r\n");
                thread::sleep(Duration::from_millis(20));
            }
        });
        // A pty ignores the rate, so every try hears clean text: the first wins.
        let (best, tries) = auto_baud(&name, &[115200, 9600], Duration::from_millis(200)).unwrap();
        stop.store(true, Ordering::Relaxed);
        talker.join().unwrap();
        drop(device);
        assert_eq!(tries.len(), 2);
        assert!(tries.iter().all(|t| t.bytes >= 8 && t.score > 1.0), "{tries:?}");
        assert!(best.is_some());
    }

    #[cfg(unix)]
    #[test]
    fn session_reads_lines_over_a_pty() {
        use serialport::TTYPort;
        use std::sync::mpsc;
        let (mut host, device) = TTYPort::pair().expect("pty pair");
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let sink: EventSink = Arc::new(move |e| {
            let _ = tx.lock().unwrap().send(e);
        });
        let mut device: Box<dyn SerialPort> = Box::new(device);
        device.set_timeout(Duration::from_millis(20)).unwrap();
        let mut s = Session::from_port(
            SessionParams { port: "pty".into(), baud: 115200 },
            device,
            sink,
        )
        .unwrap();
        host.write_all(b"hello\nv:1,w:2\n").unwrap();
        let got: Vec<_> = (0..2).map(|_| rx.recv_timeout(Duration::from_secs(2)).unwrap()).collect();
        match &got[0] {
            SerialEvent::Line { text, plot, t } => {
                assert_eq!((text.as_str(), plot.len()), ("hello", 0));
                assert!(*t > 1_700_000_000_000, "timestamp is unix ms");
            }
            e => panic!("unexpected {e:?}"),
        }
        match &got[1] {
            SerialEvent::Line { plot, .. } => assert_eq!(plot.len(), 2),
            e => panic!("unexpected {e:?}"),
        }
        s.write(b"ping\n").unwrap();
        let mut buf = [0u8; 16];
        host.set_timeout(Duration::from_secs(1)).unwrap();
        let n = host.read(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"ping\n");
        s.close();
    }
}
