//! Hamlib network daemons: `rigctld` (default port 4532) and `rotctld` (4533).

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

pub struct Ctl {
    w: TcpStream,
    r: BufReader<TcpStream>,
}

impl Ctl {
    pub fn connect(addr: &str, default_port: u16) -> std::io::Result<Ctl> {
        let a = if addr.contains(':') { addr.to_string() } else { format!("{addr}:{default_port}") };
        let s = match a.parse() {
            Ok(sa) => TcpStream::connect_timeout(&sa, Duration::from_secs(3))?,
            Err(_) => TcpStream::connect(&a)?,
        };
        s.set_read_timeout(Some(Duration::from_secs(3)))?;
        s.set_nodelay(true)?;
        Ok(Ctl { w: s.try_clone()?, r: BufReader::new(s) })
    }

    /// Send a command and read `lines` reply lines (an `RPRT n` line ends early).
    pub fn ask(&mut self, cmd: &str, lines: usize) -> Result<Vec<String>, String> {
        self.w.write_all(format!("{cmd}\n").as_bytes()).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        while out.len() < lines {
            let mut l = String::new();
            if self.r.read_line(&mut l).map_err(|e| e.to_string())? == 0 {
                return Err("the daemon closed the connection".into());
            }
            let l = l.trim().to_string();
            if let Some(code) = l.strip_prefix("RPRT ") {
                return if code.trim() == "0" { Ok(out) } else { Err(format!("hamlib error {code} for \"{cmd}\"")) };
            }
            out.push(l);
        }
        Ok(out)
    }

    /// A set command: expects `RPRT 0`.
    pub fn set(&mut self, cmd: &str) -> Result<(), String> {
        self.ask(cmd, usize::MAX).map(|_| ())
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct RigStatus {
    pub freq: f64,
    pub mode: String,
    pub passband: i64,
    pub ptt: bool,
    /// dB relative to S9, when the rig reports it.
    pub strength: Option<f64>,
}

pub fn status(c: &mut Ctl) -> Result<RigStatus, String> {
    let freq = c.ask("f", 1)?.first().and_then(|x| x.parse().ok()).ok_or("bad frequency reply")?;
    let m = c.ask("m", 2)?;
    // Not every rig can report PTT (Hamlib -11, "feature not available";
    // the dummy rig is one): treat that as "not transmitting" rather than
    // failing the whole status read. Found by the integration tier.
    let ptt = c.ask("t", 1).ok().and_then(|v| v.first().cloned()).is_some_and(|x| x == "1");
    let strength = c.ask("l STRENGTH", 1).ok().and_then(|v| v.first().and_then(|x| x.parse().ok()));
    Ok(RigStatus { freq, mode: m.first().cloned().unwrap_or_default(), passband: m.get(1).and_then(|x| x.parse().ok()).unwrap_or(0), ptt, strength })
}

/// Transmit watchdog. PTT stays keyed only while keep-alives arrive (the
/// operator is holding the button) and never longer than `max_tx`.
#[derive(Debug, Clone)]
pub struct Watchdog {
    pub max_tx: Duration,
    pub beat_timeout: Duration,
    keyed_at: Option<Instant>,
    last_beat: Option<Instant>,
}

impl Watchdog {
    pub fn new(max_tx: Duration, beat_timeout: Duration) -> Watchdog {
        Watchdog { max_tx, beat_timeout, keyed_at: None, last_beat: None }
    }
    pub fn keyed(&mut self, now: Instant) {
        self.keyed_at = Some(now);
        self.last_beat = Some(now);
    }
    pub fn beat(&mut self, now: Instant) {
        if self.keyed_at.is_some() {
            self.last_beat = Some(now);
        }
    }
    pub fn released(&mut self) {
        self.keyed_at = None;
        self.last_beat = None;
    }
    pub fn is_keyed(&self) -> bool {
        self.keyed_at.is_some()
    }
    /// Why PTT must drop now, if it must.
    pub fn check(&self, now: Instant) -> Option<&'static str> {
        let k = self.keyed_at?;
        if now.duration_since(k) >= self.max_tx {
            return Some("maximum transmit time reached");
        }
        if self.last_beat.is_none_or(|b| now.duration_since(b) >= self.beat_timeout) {
            return Some("the PTT button was released or the app stopped responding");
        }
        None
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::net::TcpListener;

    /// A fake rigctld: 14.074 MHz USB, PTT off, S9+0.
    pub fn fake_rigctld() -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log2 = log.clone();
        std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut w = s.try_clone().unwrap();
            let (mut f, mut ptt) = (14_074_000u64, 0);
            for line in BufReader::new(s).lines() {
                let Ok(line) = line else { break };
                log2.lock().unwrap().push(line.clone());
                let p: Vec<&str> = line.split_whitespace().collect();
                let r = match p.first().copied() {
                    Some("f") => format!("{f}\n"),
                    Some("F") => { f = p[1].parse().unwrap(); "RPRT 0\n".into() }
                    Some("m") => "USB\n2400\n".into(),
                    Some("t") => format!("{ptt}\n"),
                    Some("T") => { ptt = p[1].parse().unwrap(); "RPRT 0\n".into() }
                    Some("l") => "0\n".into(),
                    _ => "RPRT -11\n".into(),
                };
                let _ = w.write_all(r.as_bytes());
            }
        });
        (addr, log)
    }

    #[test]
    fn rig_status_and_set() {
        let (addr, log) = fake_rigctld();
        let mut c = Ctl::connect(&addr, 4532).unwrap();
        let st = status(&mut c).unwrap();
        assert_eq!((st.freq, st.mode.as_str(), st.passband, st.ptt, st.strength), (14_074_000.0, "USB", 2400, false, Some(0.0)));
        c.set("F 7074000").unwrap();
        assert_eq!(status(&mut c).unwrap().freq, 7_074_000.0);
        assert!(c.set("X nonsense").unwrap_err().contains("-11"));
        assert!(log.lock().unwrap().contains(&"F 7074000".to_string()));
    }

    #[test]
    fn watchdog_drops_ptt() {
        let t0 = Instant::now();
        let mut w = Watchdog::new(Duration::from_secs(180), Duration::from_millis(1500));
        assert_eq!(w.check(t0), None);
        w.keyed(t0);
        assert_eq!(w.check(t0 + Duration::from_millis(1000)), None);
        assert!(w.check(t0 + Duration::from_millis(1600)).unwrap().contains("released"));
        // Keep-alives every second keep it keyed… up to the maximum.
        for s in 1..180 {
            w.beat(t0 + Duration::from_secs(s));
        }
        assert_eq!(w.check(t0 + Duration::from_millis(179_500)), None);
        assert!(w.check(t0 + Duration::from_secs(180)).unwrap().contains("maximum"));
        w.released();
        assert_eq!(w.check(t0 + Duration::from_secs(200)), None);
    }
}
