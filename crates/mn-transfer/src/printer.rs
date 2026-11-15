//! Printer telemetry (§3.8.1, §3.8.5): Moonraker (Klipper) and OctoPrint
//! status over HTTP polling, a state machine that turns successive statuses
//! into `on_print_*` events, webcam snapshots and the build log.
//!
//! Bambu Lab printers report over MQTT with TLS on port 8883 (user `bblp`,
//! the LAN access code as password). Their certificate is self-signed, so it
//! is pinned on first use (see [`crate::mqtt`]). Bambu printers are watched
//! read-only: starting a print on one is not supported.

use crate::{Result, TransferError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Moonraker,
    Octoprint,
    Bambu,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrinterConfig {
    pub name: String,
    pub kind: Kind,
    /// `http://voron.local` (Moonraker, port 7125 or behind nginx) or `http://octopi.local`.
    pub url: String,
    #[serde(default)]
    pub api_key: Option<String>,
    /// Webcam snapshot URL; `None` = the usual default for the kind.
    #[serde(default)]
    pub snapshot_url: Option<String>,
    /// Multi-material slot (or `default`) whose spool is charged after a print.
    #[serde(default)]
    pub spool_slot: Option<String>,
    /// Bambu Lab: printer serial number (the MQTT topic is `device/<serial>/report`).
    #[serde(default)]
    pub serial: Option<String>,
    /// Bambu Lab: pinned SHA-256 of the printer's TLS certificate (set on first connect).
    #[serde(default)]
    pub cert_sha256: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Offline,
    Standby,
    Printing,
    Paused,
    Complete,
    Cancelled,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Status {
    pub state: State,
    pub file: Option<String>,
    /// 0..1
    pub progress: Option<f64>,
    pub print_duration_s: Option<f64>,
    pub filament_mm: Option<f64>,
    pub layer: Option<u32>,
    pub total_layers: Option<u32>,
    pub extruder: Option<(f64, f64)>,
    pub bed: Option<(f64, f64)>,
    pub message: Option<String>,
}

impl Status {
    pub fn offline(msg: impl Into<String>) -> Self {
        Status { state: State::Offline, file: None, progress: None, print_duration_s: None, filament_mm: None, layer: None, total_layers: None, extruder: None, bed: None, message: Some(msg.into()) }
    }
}

fn f(v: &Value, path: &[&str]) -> Option<f64> {
    path.iter().try_fold(v, |acc, k| acc.get(k))?.as_f64()
}

fn s(v: &Value, path: &[&str]) -> Option<String> {
    path.iter().try_fold(v, |acc, k| acc.get(k))?.as_str().map(str::to_string).filter(|x| !x.is_empty())
}

fn temp(v: &Value, key: &str) -> Option<(f64, f64)> {
    Some((f(v, &[key, "temperature"])?, f(v, &[key, "target"]).unwrap_or(0.0)))
}

/// Parse `GET /printer/objects/query?print_stats&virtual_sdcard&extruder&heater_bed`.
pub fn parse_moonraker(v: &Value) -> Status {
    let st = v.pointer("/result/status").unwrap_or(&Value::Null);
    let state = match s(st, &["print_stats", "state"]).as_deref() {
        Some("printing") => State::Printing,
        Some("paused") => State::Paused,
        Some("complete") => State::Complete,
        Some("cancelled") => State::Cancelled,
        Some("error") => State::Error,
        _ => State::Standby,
    };
    Status {
        state,
        file: s(st, &["print_stats", "filename"]),
        progress: f(st, &["virtual_sdcard", "progress"]),
        print_duration_s: f(st, &["print_stats", "print_duration"]),
        filament_mm: f(st, &["print_stats", "filament_used"]),
        layer: f(st, &["print_stats", "info", "current_layer"]).map(|x| x as u32),
        total_layers: f(st, &["print_stats", "info", "total_layer"]).map(|x| x as u32),
        extruder: temp(st, "extruder"),
        bed: temp(st, "heater_bed"),
        message: s(st, &["print_stats", "message"]),
    }
}

/// Parse OctoPrint `GET /api/job` and `GET /api/printer` (the latter may be absent when disconnected).
pub fn parse_octoprint(job: &Value, printer: Option<&Value>) -> Status {
    let text = s(job, &["state"]).unwrap_or_default();
    let low = text.to_lowercase();
    let state = if low.starts_with("offline") || low.contains("closed") {
        State::Offline
    } else if low.contains("error") {
        State::Error
    } else if low.starts_with("printing") || low.starts_with("starting") || low.starts_with("finishing") {
        State::Printing
    } else if low.starts_with("paus") {
        State::Paused
    } else if low.starts_with("cancel") {
        State::Cancelled
    } else {
        State::Standby
    };
    let p = printer.unwrap_or(&Value::Null);
    Status {
        state,
        file: s(job, &["job", "file", "name"]),
        progress: f(job, &["progress", "completion"]).map(|c| c / 100.0),
        print_duration_s: f(job, &["progress", "printTime"]),
        filament_mm: f(job, &["job", "filament", "tool0", "length"]),
        layer: None,
        total_layers: None,
        extruder: printer.is_some().then(|| (f(p, &["temperature", "tool0", "actual"]).unwrap_or(0.0), f(p, &["temperature", "tool0", "target"]).unwrap_or(0.0))),
        bed: printer.is_some().then(|| (f(p, &["temperature", "bed", "actual"]).unwrap_or(0.0), f(p, &["temperature", "bed", "target"]).unwrap_or(0.0))),
        message: (state == State::Error).then_some(text),
    }
}

fn base(url: &str) -> String {
    url.trim_end_matches('/').to_string()
}

fn keyed(r: reqwest::RequestBuilder, key: &Option<String>) -> reqwest::RequestBuilder {
    match key {
        Some(k) if !k.is_empty() => r.header("X-Api-Key", k),
        _ => r,
    }
}

/// Poll once. Network failures come back as `State::Offline` with the reason.
/// Bambu printers push their state; this returns the latest report.
pub async fn poll(client: &reqwest::Client, cfg: &PrinterConfig) -> Status {
    if cfg.kind == Kind::Bambu {
        return bambu::latest(cfg, true);
    }
    let timeout = Duration::from_secs(5);
    let get = |path: String| keyed(client.get(format!("{}{path}", base(&cfg.url))).timeout(timeout), &cfg.api_key).send();
    match cfg.kind {
        Kind::Moonraker => match get("/printer/objects/query?print_stats&virtual_sdcard&extruder&heater_bed".into()).await {
            Ok(r) if r.status().is_success() => match r.json::<Value>().await {
                Ok(v) => parse_moonraker(&v),
                Err(e) => Status::offline(format!("bad reply: {e}")),
            },
            Ok(r) => Status::offline(format!("HTTP {}", r.status())),
            Err(e) => Status::offline(e.to_string()),
        },
        Kind::Octoprint => {
            let job = match get("/api/job".into()).await {
                Ok(r) if r.status().is_success() => r.json::<Value>().await.ok(),
                Ok(r) => return Status::offline(format!("HTTP {}{}", r.status(), if r.status().as_u16() == 403 { " (check the API key)" } else { "" })),
                Err(e) => return Status::offline(e.to_string()),
            };
            let printer = match get("/api/printer".into()).await {
                Ok(r) if r.status().is_success() => r.json::<Value>().await.ok(),
                _ => None,
            };
            match job {
                Some(j) => parse_octoprint(&j, printer.as_ref()),
                None => Status::offline("bad reply"),
            }
        }
        Kind::Bambu => unreachable!(),
    }
}

/// Parse the accumulated `print` object of Bambu Lab `device/<serial>/report` messages.
pub fn parse_bambu(p: &Value) -> Status {
    let state = match s(p, &["gcode_state"]).as_deref() {
        Some("RUNNING") | Some("PREPARE") | Some("SLICING") => State::Printing,
        Some("PAUSE") => State::Paused,
        Some("FINISH") => State::Complete,
        Some("FAILED") => State::Error,
        _ => State::Standby,
    };
    let pair = |a: &str, b: &str| f(p, &[a]).map(|t| (t, f(p, &[b]).unwrap_or(0.0)));
    Status {
        state,
        file: s(p, &["subtask_name"]).or_else(|| s(p, &["gcode_file"])),
        progress: f(p, &["mc_percent"]).map(|x| x / 100.0),
        print_duration_s: None,
        filament_mm: None,
        layer: f(p, &["layer_num"]).map(|x| x as u32),
        total_layers: f(p, &["total_layer_num"]).map(|x| x as u32),
        extruder: pair("nozzle_temper", "nozzle_target_temper"),
        bed: pair("bed_temper", "bed_target_temper"),
        message: match (state, f(p, &["print_error"])) {
            (State::Error, Some(code)) if code != 0.0 => Some(format!("printer error {:08X}", code as u64)),
            (State::Error, _) => Some("print failed".into()),
            _ => f(p, &["mc_remaining_time"]).filter(|m| *m > 0.0 && state == State::Printing).map(|m| format!("{} left", hms(m * 60.0))),
        },
    }
}

/// Merge a (possibly partial) report into the accumulated `print` object.
pub fn merge_bambu(acc: &mut Value, report: &Value) {
    let Some(p) = report.get("print").and_then(Value::as_object) else { return };
    if !acc.is_object() {
        *acc = Value::Object(Default::default());
    }
    let a = acc.as_object_mut().unwrap();
    for (k, v) in p {
        a.insert(k.clone(), v.clone());
    }
}

pub mod bambu {
    //! One background MQTT session per configured Bambu printer.
    use super::*;
    use crate::mqtt::{self, Broker, Pinned};
    use rumqttc::{AsyncClient, Event, Packet, QoS};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock};
    use tokio_util::sync::CancellationToken;

    struct Watch {
        key: String,
        status: Arc<Mutex<Status>>,
        seen_cert: Arc<Mutex<Option<String>>>,
        cancel: CancellationToken,
    }

    fn watches() -> &'static Mutex<HashMap<String, Watch>> {
        static W: OnceLock<Mutex<HashMap<String, Watch>>> = OnceLock::new();
        W.get_or_init(Default::default)
    }

    pub fn host_of(url: &str) -> String {
        let h = url.trim().trim_start_matches("mqtts://").trim_start_matches("mqtt://").trim_start_matches("https://").trim_start_matches("http://");
        h.split('/').next().unwrap_or("").to_string()
    }

    /// Start (or keep) the session for `cfg` and return its latest status.
    pub fn latest(cfg: &PrinterConfig, tls: bool) -> Status {
        let key = format!("{}|{}|{:?}|{:?}|{:?}", cfg.url, tls, cfg.serial, cfg.api_key, cfg.cert_sha256);
        let mut w = watches().lock().unwrap();
        if w.get(&cfg.name).is_none_or(|x| x.key != key) {
            if let Some(old) = w.remove(&cfg.name) {
                old.cancel.cancel();
            }
            let watch = Watch { key, status: Arc::new(Mutex::new(Status::offline("connecting"))), seen_cert: Arc::new(Mutex::new(None)), cancel: CancellationToken::new() };
            tokio::spawn(run(cfg.clone(), tls, watch.status.clone(), watch.seen_cert.clone(), watch.cancel.clone()));
            w.insert(cfg.name.clone(), watch);
        }
        let st = w[&cfg.name].status.lock().unwrap().clone();
        st
    }

    /// The certificate fingerprint seen on the last TLS connection (for pinning).
    pub fn seen_cert(name: &str) -> Option<String> {
        watches().lock().unwrap().get(name).and_then(|w| w.seen_cert.lock().unwrap().clone())
    }

    pub fn stop(name: &str) {
        if let Some(w) = watches().lock().unwrap().remove(name) {
            w.cancel.cancel();
        }
    }

    async fn run(cfg: PrinterConfig, tls: bool, status: Arc<Mutex<Status>>, seen: Arc<Mutex<Option<String>>>, cancel: CancellationToken) {
        let Some(serial) = cfg.serial.clone().filter(|s| !s.trim().is_empty()) else {
            *status.lock().unwrap() = Status::offline("set the printer's serial number");
            return;
        };
        let serial = serial.trim().to_string();
        let broker = Broker { host: host_of(&cfg.url).split(':').next().unwrap_or("").to_string(), port: url_port(&cfg.url).or(Some(8883)), tls, user: Some("bblp".into()), password: cfg.api_key.clone() };
        while !cancel.is_cancelled() {
            let o = mqtt::options(&broker, tls.then(|| Pinned::config(cfg.cert_sha256.clone(), seen.clone())));
            let (c, mut ev) = AsyncClient::new(o, 16);
            let report = format!("device/{serial}/report");
            let _ = c.subscribe(report.as_str(), QoS::AtMostOnce).await;
            // Ask for a full status: reports after this are partial updates.
            let _ = c.publish(format!("device/{serial}/request"), QoS::AtMostOnce, false, br#"{"pushing":{"sequence_id":"0","command":"pushall"}}"#.to_vec()).await;
            let mut acc = Value::Null;
            loop {
                let e = tokio::select! {
                    _ = cancel.cancelled() => { let _ = c.disconnect().await; return; }
                    e = ev.poll() => e,
                };
                match e {
                    Ok(Event::Incoming(Packet::Publish(p))) if p.topic == report => {
                        if let Ok(v) = serde_json::from_slice::<Value>(&p.payload) {
                            merge_bambu(&mut acc, &v);
                            if acc.get("gcode_state").is_some() {
                                *status.lock().unwrap() = parse_bambu(&acc);
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(e) => {
                        let msg = e.to_string();
                        let msg = if msg.contains("certificate changed") || msg.contains("General") { format!("TLS: {msg}") } else { msg };
                        *status.lock().unwrap() = Status::offline(format!("MQTT: {msg}"));
                        break;
                    }
                }
            }
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
            }
        }
    }

    fn url_port(url: &str) -> Option<u16> {
        host_of(url).rsplit_once(':').and_then(|(_, p)| p.parse().ok())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum PrintEvent {
    Start { file: Option<String> },
    Layer { layer: u32, total: Option<u32> },
    Pause,
    Resume,
    Finish { file: Option<String>, duration_s: Option<f64>, filament_mm: Option<f64> },
    Error { message: String },
    BedTempReached { temp: f64 },
}

/// Turns successive statuses into events. The first status only primes it
/// (a print already running when the app starts does not count as a start).
#[derive(Debug, Default)]
pub struct Tracker {
    last: Option<Status>,
    bed_reached: bool,
}

impl Tracker {
    pub fn feed(&mut self, now: Status) -> Vec<PrintEvent> {
        let mut ev = Vec::new();
        let Some(prev) = self.last.replace(now.clone()) else {
            self.bed_reached = matches!(now.bed, Some((t, target)) if target > 0.0 && (t - target).abs() <= 1.5);
            return ev;
        };
        if now.state == State::Offline {
            // Keep the last real state so a network blip does not look like a new print.
            self.last = Some(prev);
            return ev;
        }
        use State::*;
        let active = |s: State| matches!(s, Printing | Paused);
        match (prev.state, now.state) {
            (p, Printing) if !active(p) => ev.push(PrintEvent::Start { file: now.file.clone() }),
            (Printing, Paused) => ev.push(PrintEvent::Pause),
            (Paused, Printing) => ev.push(PrintEvent::Resume),
            (p, Complete) if active(p) => ev.push(PrintEvent::Finish {
                file: now.file.clone().or(prev.file.clone()),
                duration_s: now.print_duration_s.or(prev.print_duration_s),
                filament_mm: now.filament_mm.or(prev.filament_mm),
            }),
            // OctoPrint goes straight back to "Operational" after a print; use progress to tell finish from cancel.
            (p, Standby) if active(p) && prev.progress.is_some_and(|x| x >= 0.995) => ev.push(PrintEvent::Finish { file: prev.file.clone(), duration_s: prev.print_duration_s, filament_mm: prev.filament_mm }),
            (p, Standby) if active(p) => ev.push(PrintEvent::Error { message: "print stopped before completion".into() }),
            (p, Cancelled) if active(p) => ev.push(PrintEvent::Error { message: "print cancelled".into() }),
            (p, Error) if p != Error => ev.push(PrintEvent::Error { message: now.message.clone().unwrap_or_else(|| "printer error".into()) }),
            _ => {}
        }
        if now.state == Printing {
            if let Some(l) = now.layer {
                if prev.layer != Some(l) && l > 0 {
                    ev.push(PrintEvent::Layer { layer: l, total: now.total_layers });
                }
            }
        }
        match now.bed {
            Some((t, target)) if target > 0.0 && (t - target).abs() <= 1.5 => {
                if !self.bed_reached {
                    ev.push(PrintEvent::BedTempReached { temp: target });
                }
                self.bed_reached = true;
            }
            _ => self.bed_reached = false,
        }
        ev
    }
}

pub fn default_snapshot_url(cfg: &PrinterConfig) -> String {
    match cfg.kind {
        Kind::Moonraker | Kind::Octoprint => format!("{}/webcam/?action=snapshot", base(&cfg.url)),
        // X1 cameras are RTSP and P1/A1 use a private stream: no snapshot unless a URL is set.
        Kind::Bambu => String::new(),
    }
}

/// Fetch a JPEG from the webcam. `None` when there is no camera.
pub async fn snapshot(client: &reqwest::Client, cfg: &PrinterConfig) -> Option<Vec<u8>> {
    let url = cfg.snapshot_url.clone().filter(|u| !u.is_empty()).unwrap_or_else(|| default_snapshot_url(cfg));
    if url.is_empty() {
        return None;
    }
    let r = client.get(url).timeout(Duration::from_secs(8)).send().await.ok()?;
    if !r.status().is_success() {
        return None;
    }
    let b = r.bytes().await.ok()?;
    (b.len() > 3 && b[..3] == [0xFF, 0xD8, 0xFF]).then(|| b.to_vec())
}

fn hms(s: f64) -> String {
    let s = s.round() as u64;
    match (s / 3600, s % 3600 / 60) {
        (0, m) => format!("{m} min"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// One build-log entry (Markdown). `image` is a path relative to the log file.
pub fn log_entry(when: &str, printer: &str, ev: &PrintEvent, grams: Option<f64>, image: Option<&str>) -> String {
    let (file, result) = match ev {
        PrintEvent::Finish { file, duration_s, filament_mm } => {
            let mut r = "finished".to_string();
            if let Some(d) = duration_s {
                r.push_str(&format!(" in {}", hms(*d)));
            }
            if let Some(mm) = filament_mm {
                r.push_str(&format!(" · {:.2} m filament", mm / 1000.0));
            }
            if let Some(g) = grams {
                r.push_str(&format!(" ({g:.1} g)"));
            }
            (file.clone(), r)
        }
        PrintEvent::Error { message } => (None, format!("stopped: {message}")),
        other => (None, format!("{other:?}")),
    };
    let mut out = format!("\n## {when} · {}\n\n- Printer: {printer}\n- Result: {result}\n", file.as_deref().unwrap_or("print"));
    if let Some(img) = image {
        out.push_str(&format!("\n![{} snapshot]({img})\n", file.as_deref().unwrap_or("print")));
    }
    out
}

pub const LOG_HEADER: &str = "# Build log\n\nWritten by Maker's Notebook when a print finishes or stops.\n";

/// Upload G-code and start printing it. **Starts heaters and motors**: call only after the user confirmed.
pub async fn start_print(client: &reqwest::Client, cfg: &PrinterConfig, file_name: &str, gcode: Vec<u8>) -> Result<()> {
    if !file_name.to_lowercase().ends_with(".gcode") || file_name.contains(['/', '\\']) {
        return Err(TransferError::Invalid("pick a .gcode file (bare file name)".into()));
    }
    let boundary = "----makersnotebookprint";
    let mut body = Vec::new();
    body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"print\"\r\n\r\ntrue\r\n").as_bytes());
    body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{file_name}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
    body.extend_from_slice(&gcode);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let path = match cfg.kind {
        Kind::Moonraker => "/server/files/upload",
        Kind::Octoprint => "/api/files/local",
        Kind::Bambu => return Err(TransferError::Invalid("starting prints on Bambu Lab printers is not supported; send the job from Bambu Studio".into())),
    };
    let r = keyed(client.post(format!("{}{path}", base(&cfg.url))), &cfg.api_key)
        .header("content-type", format!("multipart/form-data; boundary={boundary}"))
        .body(body)
        .timeout(Duration::from_secs(120))
        .send()
        .await?;
    if !r.status().is_success() {
        return Err(TransferError::Http(format!("the printer refused the job: HTTP {} {}", r.status(), r.text().await.unwrap_or_default().chars().take(200).collect::<String>())));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn mr(state: &str, layer: u32, bed: f64, progress: f64) -> Status {
        parse_moonraker(&json!({"result":{"status":{
            "print_stats":{"state":state,"filename":"benchy.gcode","print_duration":3600.0,"filament_used":4210.0,"info":{"current_layer":layer,"total_layer":150}},
            "virtual_sdcard":{"progress":progress},
            "extruder":{"temperature":215.0,"target":215.0},
            "heater_bed":{"temperature":bed,"target":60.0}}}}))
    }

    #[test]
    fn moonraker_lifecycle() {
        let mut t = Tracker::default();
        assert!(t.feed(mr("standby", 0, 25.0, 0.0)).is_empty(), "first status primes");
        assert_eq!(t.feed(mr("printing", 0, 40.0, 0.0)), vec![PrintEvent::Start { file: Some("benchy.gcode".into()) }]);
        assert_eq!(t.feed(mr("printing", 0, 59.5, 0.0)), vec![PrintEvent::BedTempReached { temp: 60.0 }]);
        assert_eq!(t.feed(mr("printing", 1, 60.0, 0.01)), vec![PrintEvent::Layer { layer: 1, total: Some(150) }]);
        assert!(t.feed(Status::offline("blip")).is_empty());
        assert!(t.feed(mr("printing", 1, 60.0, 0.5)).is_empty(), "a blip is not a new print");
        assert_eq!(t.feed(mr("paused", 1, 60.0, 0.5)), vec![PrintEvent::Pause]);
        assert_eq!(t.feed(mr("printing", 1, 60.0, 0.5)), vec![PrintEvent::Resume]);
        let fin = t.feed(mr("complete", 150, 60.0, 1.0));
        assert_eq!(fin, vec![PrintEvent::Finish { file: Some("benchy.gcode".into()), duration_s: Some(3600.0), filament_mm: Some(4210.0) }]);
        assert!(t.feed(mr("complete", 150, 60.0, 1.0)).is_empty());
        let mut t2 = Tracker::default();
        t2.feed(mr("printing", 3, 60.0, 0.2));
        assert!(matches!(t2.feed(mr("cancelled", 3, 60.0, 0.2))[0], PrintEvent::Error { .. }));
    }

    #[test]
    fn octoprint_parsing_and_finish_by_progress() {
        let job = |state: &str, c: f64| json!({"state":state,"job":{"file":{"name":"coin.gcode"},"filament":{"tool0":{"length":1200.0}}},"progress":{"completion":c,"printTime":600}});
        let pr = json!({"temperature":{"tool0":{"actual":210.0,"target":210.0},"bed":{"actual":55.0,"target":60.0}}});
        let s = parse_octoprint(&job("Printing", 42.0), Some(&pr));
        assert_eq!((s.state, s.progress, s.bed), (State::Printing, Some(0.42), Some((55.0, 60.0))));
        assert_eq!(parse_octoprint(&job("Offline", 0.0), None).state, State::Offline);
        assert_eq!(parse_octoprint(&job("Offline after error", 0.0), None).state, State::Offline);
        assert_eq!(parse_octoprint(&job("Error: thermal runaway", 0.0), None).state, State::Error);
        let mut t = Tracker::default();
        t.feed(parse_octoprint(&job("Operational", 0.0), None));
        t.feed(parse_octoprint(&job("Printing", 99.9), None));
        assert!(matches!(t.feed(parse_octoprint(&job("Operational", 0.0), None))[0], PrintEvent::Finish { .. }));
        t.feed(parse_octoprint(&job("Printing", 40.0), None));
        assert!(matches!(t.feed(parse_octoprint(&job("Operational", 0.0), None))[0], PrintEvent::Error { .. }));
    }

    #[test]
    fn build_log_entry() {
        let e = log_entry("2026-11-12 14:03", "Voron", &PrintEvent::Finish { file: Some("benchy.gcode".into()), duration_s: Some(4323.0), filament_mm: Some(4210.0) }, Some(12.6), Some("build_log/benchy.jpg"));
        assert!(e.contains("## 2026-11-12 14:03 · benchy.gcode"));
        assert!(e.contains("finished in 1 h 12 min · 4.21 m filament (12.6 g)"));
        assert!(e.contains("![benchy.gcode snapshot](build_log/benchy.jpg)"));
    }

    #[tokio::test]
    async fn polling_snapshot_and_dispatch_against_a_mock() {
        use crate::testserver::{serve, Req};
        let h: crate::testserver::Handler = std::sync::Arc::new(|r: &Req| match (r.method.as_str(), r.path.split('?').next().unwrap()) {
            ("GET", "/printer/objects/query") => (200, vec![("content-type".into(), "application/json".into())], json!({"result":{"status":{"print_stats":{"state":"printing","filename":"a.gcode"}}}}).to_string().into_bytes()),
            ("GET", "/webcam/") => (200, vec![], vec![0xFF, 0xD8, 0xFF, 0xE0, 1, 2]),
            ("POST", "/server/files/upload") => (201, vec![], b"{}".to_vec()),
            _ => (404, vec![], vec![]),
        });
        let (url, log) = serve(h).await;
        let cfg = PrinterConfig { name: "v".into(), kind: Kind::Moonraker, url: url.clone(), api_key: Some("k".into()), snapshot_url: None, spool_slot: None, serial: None, cert_sha256: None };
        let c = reqwest::Client::new();
        let s = poll(&c, &cfg).await;
        assert_eq!((s.state, s.file.as_deref()), (State::Printing, Some("a.gcode")));
        assert!(log.lock().unwrap()[0].headers.contains("x-api-key: k"));
        assert_eq!(snapshot(&c, &cfg).await.unwrap().len(), 6);
        start_print(&c, &cfg, "cal.gcode", b"G28\n".to_vec()).await.unwrap();
        let body = String::from_utf8_lossy(&log.lock().unwrap().last().unwrap().body).to_string();
        assert!(body.contains("name=\"print\"\r\n\r\ntrue") && body.contains("filename=\"cal.gcode\""));
        assert!(start_print(&c, &cfg, "../x.gcode", vec![]).await.is_err());
        let off = PrinterConfig { url: "http://127.0.0.1:1".into(), ..cfg };
        assert_eq!(poll(&c, &off).await.state, State::Offline);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn bambu_reports_over_mqtt() {
        let (port, log) = crate::mqtt::fakebroker::start().await;
        let cfg = PrinterConfig { name: "x1c".into(), kind: Kind::Bambu, url: format!("mqtt://127.0.0.1:{port}"), api_key: Some("12345678".into()), snapshot_url: None, spool_slot: None, serial: Some("01S00A".into()), cert_sha256: None };
        assert_eq!(bambu::latest(&cfg, false).state, State::Offline);
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(log.lock().unwrap().iter().any(|(t, p)| t == "device/01S00A/request" && String::from_utf8_lossy(p).contains("pushall")));
        let b = crate::mqtt::Broker { host: "127.0.0.1".into(), port: Some(port), tls: false, user: None, password: None };
        let full = json!({"print": {"gcode_state": "RUNNING", "mc_percent": 40, "layer_num": 12, "total_layer_num": 80, "nozzle_temper": 219.5, "nozzle_target_temper": 220, "bed_temper": 55.0, "bed_target_temper": 55, "subtask_name": "bracket", "mc_remaining_time": 75}});
        crate::mqtt::publish(&b, "device/01S00A/report", full.to_string().as_bytes(), 0, false).await.unwrap();
        // A partial update keeps the other fields.
        crate::mqtt::publish(&b, "device/01S00A/report", br#"{"print":{"layer_num":13}}"#, 0, false).await.unwrap();
        tokio::time::sleep(Duration::from_millis(400)).await;
        let st = bambu::latest(&cfg, false);
        assert_eq!((st.state, st.layer, st.total_layers, st.file.as_deref()), (State::Printing, Some(13), Some(80), Some("bracket")));
        assert_eq!(st.progress, Some(0.4));
        assert_eq!(st.message.as_deref(), Some("1 h 15 min left"));
        let mut t = Tracker::default();
        t.feed(st);
        let done = parse_bambu(&json!({"gcode_state": "FINISH", "subtask_name": "bracket"}));
        assert!(matches!(t.feed(done)[..], [PrintEvent::Finish { .. }]));
        assert!(start_print(&reqwest::Client::new(), &cfg, "a.gcode", vec![]).await.is_err());
        bambu::stop("x1c");
    }
}
