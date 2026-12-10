//! Built-in tools. The app implements [`BenchHost`]; this crate stays free
//! of serial, VCS and toolchain dependencies.
//!
//! `render_cad_assembly` is intentionally absent: OpenSCAD runs as WASM in
//! the webview, so it can only be offered once the chat layer can call back
//! into the frontend.

use crate::tool::*;
use crate::Gateway;
use mn_privacy::Policy;
use regex::Regex;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const MAX_SERIAL_MS: u64 = 10_000;
pub const MAX_SERIAL_LINES: usize = 2_000;
pub const MAX_LIST: usize = 500;
pub const MAX_DIFF_BYTES: usize = 64 * 1024;
const BAUDS: [u32; 12] = [300, 1200, 2400, 4800, 9600, 19200, 38400, 57600, 115200, 230400, 460800, 921600];

/// Project root + privacy policy. Every file-reading tool goes through it.
pub trait ProjectAccess: Send + Sync {
    fn project_root(&self) -> Result<PathBuf, String>;
    fn privacy_policy(&self) -> Result<Policy, String>;
}

pub struct SerialRequest {
    pub port: String,
    pub baud: Option<u32>,
    pub duration: Duration,
    pub filter: Option<Regex>,
    pub max_lines: usize,
}

pub struct DiffFile {
    pub path: String,
    pub text: String,
}

pub trait BenchHost: ProjectAccess {
    /// Capture lines for `req.duration`. If the user's monitor holds the port,
    /// tap its stream instead of opening the port a second time.
    fn serial_capture(&self, req: &SerialRequest) -> Result<Vec<String>, String>;
    /// Working-tree diff, one entry per file, unified-diff text.
    fn vcs_diff(&self, path: Option<&str>) -> Result<Vec<DiffFile>, String>;
    /// `arduino-cli compile` of the configured sketch (writes the build dir only).
    fn toolchain_verify(&self) -> Result<Value, String>;
    /// Compile and upload the configured sketch to `port`, using the serial
    /// monitor handoff. `target_fqbn`, when given, must match the project.
    fn flash_firmware(&self, port: &str, target_fqbn: Option<&str>) -> Result<Value, String>;
    /// Write a ready-made firmware file (checked by [`FlashFile::from_args`]).
    fn flash_file(&self, _file: &FlashFile) -> Result<Value, String> {
        Err("flashing a firmware file is not available here".into())
    }
    /// Read voltage/current (or a DMM reading) from a connected SCPI instrument,
    /// named by its profile id.
    fn scpi_measure(&self, _instrument: &str, _channel: u32) -> Result<Value, String> {
        Err("no SCPI instruments are available here".into())
    }
    /// Latest readings from Bluetooth bench meters that are streaming.
    fn ble_readings(&self, _device: Option<&str>) -> Result<Value, String> {
        Err("no Bluetooth meter is streaming".into())
    }
    /// Read OBD-II PIDs (by key) from the connected vehicle.
    fn obd_read(&self, _keys: &[String]) -> Result<Value, String> {
        Err("no vehicle is connected".into())
    }
    /// Confirmed and pending trouble codes of the connected vehicle.
    fn obd_codes(&self) -> Result<Value, String> {
        Err("no vehicle is connected".into())
    }
    /// Clear trouble codes (mode 04); refused unless the vehicle reports 0 km/h.
    fn obd_clear(&self) -> Result<Value, String> {
        Err("no vehicle is connected".into())
    }
    /// Set a supply's voltage and/or current limit and/or switch its output.
    fn set_power_supply(&self, _instrument: &str, _channel: u32, _voltage: Option<f64>, _current: Option<f64>, _output: Option<bool>) -> Result<Value, String> {
        Err("no SCPI instruments are available here".into())
    }
}

/// Fan-out of monitor lines to temporary subscribers (the serial tap).
#[derive(Default)]
pub struct SerialTap {
    subs: Mutex<Vec<Sender<String>>>,
}

impl SerialTap {
    pub fn publish(&self, line: &str) {
        let mut s = self.subs.lock().unwrap();
        if s.is_empty() {
            return;
        }
        s.retain(|tx| tx.send(line.to_string()).is_ok());
    }
    pub fn subscribe(&self) -> Receiver<String> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.subs.lock().unwrap().push(tx);
        rx
    }
}

/// Collect lines from `rx` until `duration` elapses, applying the filter.
pub fn collect_lines(rx: &Receiver<String>, req: &SerialRequest) -> Vec<String> {
    let end = Instant::now() + req.duration;
    let mut out = Vec::new();
    while out.len() < req.max_lines {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match rx.recv_timeout(left) {
            Ok(l) if req.filter.as_ref().is_none_or(|f| f.is_match(&l)) => out.push(l),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    out
}

/// How a firmware file reaches the target.
#[derive(Debug, Clone, PartialEq)]
pub enum FlashVia {
    /// The project's board on a serial port, through `arduino-cli upload --input-file`.
    Serial { port: String },
    /// A debug probe, through `probe-rs download`.
    Probe { chip: String },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FlashFormat {
    Bin,
    Hex,
    Elf,
}

/// A checked request to write a firmware file.
#[derive(Debug, Clone, PartialEq)]
pub struct FlashFile {
    /// Canonical path inside the project.
    pub path: PathBuf,
    pub rel: String,
    pub format: FlashFormat,
    pub via: FlashVia,
    /// Load address for raw `.bin` images (probe only).
    pub address: Option<u64>,
}

fn parse_address(v: &Value) -> Result<u64, String> {
    let bad = || format!("address {v} is not a number (use e.g. \"0x08000000\")");
    match v {
        Value::Number(n) => n.as_u64().ok_or_else(bad),
        Value::String(t) => {
            let t = t.trim();
            match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
                Some(h) => u64::from_str_radix(h, 16).map_err(|_| bad()),
                None => t.parse().map_err(|_| bad()),
            }
        }
        _ => Err(bad()),
    }
    .and_then(|a| if a > u32::MAX as u64 { Err(format!("address 0x{a:x} is beyond 32-bit memory")) } else { Ok(a) })
}

impl FlashFile {
    /// Check the tool arguments: the file is inside the project, has a known
    /// format, and the address fits the format and method.
    pub fn from_args(root: &Path, policy: &Policy, a: &Value) -> Result<FlashFile, String> {
        let (rel, path) = policy.resolve(root, s(a, "file").unwrap_or("")).map_err(|e| e.to_string())?;
        if !path.is_file() {
            return Err(format!("{rel} does not exist"));
        }
        let path = path.canonicalize().map_err(|e| format!("{rel}: {e}"))?;
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        let format = match ext.as_str() {
            "bin" => FlashFormat::Bin,
            "hex" | "ihex" => FlashFormat::Hex,
            "elf" | "axf" | "out" => FlashFormat::Elf,
            _ => return Err(format!("{rel}: firmware must be a .bin, .hex or .elf file")),
        };
        let target = s(a, "target").unwrap_or("").trim().to_string();
        let via = match s(a, "via").unwrap_or("") {
            "serial" => FlashVia::Serial { port: target },
            "probe" => {
                if target.is_empty() || !target.chars().all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c)) {
                    return Err("chip names use letters, digits, _ - and . (e.g. STM32F411CEUx, RP2040)".into());
                }
                FlashVia::Probe { chip: target }
            }
            v => return Err(format!("via must be \"serial\" or \"probe\", not \"{v}\"")),
        };
        let address = a.get("address").map(parse_address).transpose()?;
        match (&via, format, address) {
            (FlashVia::Serial { .. }, _, Some(_)) => {
                return Err("the serial path (arduino-cli) writes the file where the board's core puts its app and takes no address; use via \"probe\" to choose one".into())
            }
            (FlashVia::Probe { .. }, FlashFormat::Bin, None) => return Err("a raw .bin image needs an address (where it goes in the chip's memory)".into()),
            (FlashVia::Probe { .. }, FlashFormat::Hex | FlashFormat::Elf, Some(_)) => return Err(format!("{rel} carries its own addresses; leave address out")),
            _ => {}
        }
        Ok(FlashFile { path, rel, format, via, address })
    }

    /// Arguments for `probe-rs`.
    pub fn probe_rs_args(&self) -> Vec<String> {
        let FlashVia::Probe { chip } = &self.via else { return Vec::new() };
        let mut v = vec!["download".to_string(), "--chip".into(), chip.clone(), "--binary-format".into()];
        v.push(match self.format { FlashFormat::Bin => "bin", FlashFormat::Hex => "hex", FlashFormat::Elf => "elf" }.into());
        if let Some(a) = self.address {
            v.extend(["--base-address".to_string(), format!("0x{a:08x}")]);
        }
        v.push(self.path.display().to_string());
        v
    }

    /// Arguments for `arduino-cli` (the project's board).
    pub fn arduino_cli_args(&self, fqbn: &str) -> Vec<String> {
        let FlashVia::Serial { port } = &self.via else { return Vec::new() };
        vec!["upload".into(), "-b".into(), fqbn.into(), "-p".into(), port.clone(), "--input-file".into(), self.path.display().to_string()]
    }
}

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

fn fail(e: impl ToString) -> ToolError {
    ToolError::Failed(e.to_string())
}

fn truncate(mut text: String, max: usize) -> String {
    if text.len() > max {
        let mut cut = max;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push_str("\n... [truncated]");
    }
    text
}

/// File tools only (what a standalone server without the app can offer).
pub fn register_file_tools(gw: &Gateway, host: Arc<dyn ProjectAccess>) {
    let h = host.clone();
    gw.register(ToolSpec::new(
        "read_project_file",
        "Read a text file in the open project. Subject to the privacy firewall: secrets, keys and #encrypted notes are refused.",
        json!({"type":"object","required":["path"],"additionalProperties":false,
               "properties":{"path":{"type":"string","minLength":1,"maxLength":1024,"description":"Project-relative path"}}}),
        Safety::ReadOnly,
        move |a| {
            let root = h.project_root().map_err(fail)?;
            let policy = h.privacy_policy().map_err(fail)?;
            let (path, text) = policy.read_allowed(&root, s(&a, "path").unwrap_or("")).map_err(|e| ToolError::Refused(e.to_string()))?;
            Ok(json!({"path": path, "text": text}))
        },
    ));
    let h = host;
    gw.register(ToolSpec::new(
        "list_project_files",
        "List project files matching a glob (e.g. \"src/**/*.ino\"). Files hidden by the privacy firewall are omitted. At most 500 results.",
        json!({"type":"object","required":["glob"],"additionalProperties":false,
               "properties":{"glob":{"type":"string","minLength":1,"maxLength":256}}}),
        Safety::ReadOnly,
        move |a| {
            let root = h.project_root().map_err(fail)?;
            let policy = h.privacy_policy().map_err(fail)?;
            let glob = globset::Glob::new(s(&a, "glob").unwrap_or("")).map_err(|e| ToolError::InvalidArgs(vec![format!("$.glob: {e}")]))?.compile_matcher();
            let mut out = Vec::new();
            let mut stack: VecDeque<PathBuf> = VecDeque::from([PathBuf::new()]);
            let mut truncated = false;
            'walk: while let Some(rel) = stack.pop_front() {
                let Ok(rd) = std::fs::read_dir(root.join(&rel)) else { continue };
                let mut entries: Vec<_> = rd.flatten().collect();
                entries.sort_by_key(|e| e.file_name());
                for e in entries {
                    let name = e.file_name().to_string_lossy().into_owned();
                    if matches!(name.as_str(), ".git" | "node_modules" | "target") {
                        continue;
                    }
                    let rp = rel.join(&name);
                    let norm = rp.to_string_lossy().replace('\\', "/");
                    let Ok(ft) = e.file_type() else { continue };
                    if ft.is_symlink() {
                        continue;
                    }
                    if ft.is_dir() {
                        stack.push_back(rp);
                    } else if glob.is_match(&norm) && policy.permits(&norm) {
                        if out.len() >= MAX_LIST {
                            truncated = true;
                            break 'walk;
                        }
                        out.push(norm);
                    }
                }
            }
            Ok(json!({"files": out, "truncated": truncated}))
        },
    ));
}

/// Full bench tool surface.
pub fn register_all(gw: &Gateway, host: Arc<dyn BenchHost>) {
    struct Access(Arc<dyn BenchHost>);
    impl ProjectAccess for Access {
        fn project_root(&self) -> Result<PathBuf, String> {
            self.0.project_root()
        }
        fn privacy_policy(&self) -> Result<Policy, String> {
            self.0.privacy_policy()
        }
    }
    register_file_tools(gw, Arc::new(Access(host.clone())));

    let h = host.clone();
    gw.register(
        ToolSpec::new(
            "read_serial_stream",
            "Capture lines from a serial port for up to 10 seconds, optionally keeping only lines matching a regex. If the user's serial monitor has the port open, its live stream is tapped (the port is not reopened).",
            json!({"type":"object","required":["port","duration_ms"],"additionalProperties":false,
                   "properties":{
                     "port":{"type":"string","minLength":1,"maxLength":256},
                     "duration_ms":{"type":"integer","minimum":1,"maximum":MAX_SERIAL_MS},
                     "filter_regex":{"type":"string","maxLength":256},
                     "baud":{"type":"integer","enum":BAUDS,"description":"Only used when the port is not already open in the monitor (default 115200)"}}}),
            Safety::ReadOnly,
            move |a| {
                let filter = match s(&a, "filter_regex") {
                    Some(p) => Some(
                        regex::RegexBuilder::new(p)
                            .size_limit(1 << 20)
                            .build()
                            .map_err(|e| ToolError::InvalidArgs(vec![format!("$.filter_regex: {e}")]))?,
                    ),
                    None => None,
                };
                let req = SerialRequest {
                    port: s(&a, "port").unwrap_or("").to_string(),
                    baud: a.get("baud").and_then(Value::as_u64).map(|b| b as u32),
                    duration: Duration::from_millis(a.get("duration_ms").and_then(Value::as_u64).unwrap_or(1000).min(MAX_SERIAL_MS)),
                    filter,
                    max_lines: MAX_SERIAL_LINES,
                };
                let lines = h.serial_capture(&req).map_err(fail)?;
                Ok(json!({"port": req.port, "line_count": lines.len(), "lines": lines}))
            },
        )
        .device_arg("port"),
    );

    let h = host.clone();
    gw.register(ToolSpec::new(
        "get_vcs_diff",
        "Working-tree diff of the project, optionally for one path. Files hidden by the privacy firewall are omitted. Output is capped at 64 KiB.",
        json!({"type":"object","additionalProperties":false,"properties":{"path":{"type":"string","minLength":1,"maxLength":1024}}}),
        Safety::ReadOnly,
        move |a| {
            let root = h.project_root().map_err(fail)?;
            let policy = h.privacy_policy().map_err(fail)?;
            let path = s(&a, "path");
            if let Some(p) = path {
                policy.check_rel(p).map_err(|e| ToolError::Refused(e.to_string()))?;
            }
            let mut text = String::new();
            let mut omitted = 0;
            for f in h.vcs_diff(path).map_err(fail)? {
                if policy.read_allowed(&root, &f.path).is_ok() {
                    text.push_str(&f.text);
                    if !f.text.ends_with('\n') {
                        text.push('\n');
                    }
                } else {
                    omitted += 1;
                }
            }
            Ok(json!({"diff": truncate(text, MAX_DIFF_BYTES), "files_omitted_by_privacy_policy": omitted}))
        },
    ));

    let h = host.clone();
    gw.register(ToolSpec::new(
        "run_toolchain_verify",
        "Compile the project's configured sketch with arduino-cli (no upload). Touches no hardware; writes only the build directory.",
        json!({"type":"object","additionalProperties":false,"properties":{}}),
        Safety::ReadOnly,
        move |_| h.toolchain_verify().map_err(fail),
    ));

    let h = host.clone();
    gw.register(
        ToolSpec::new(
            "scpi_measure",
            "Read a connected bench instrument (connected by the user in Lab tools → Instruments): a power supply's or load's measured voltage and current, or a multimeter's reading. `instrument` is the instrument's profile id, e.g. \"rigol-dp800\". Observes only.",
            json!({"type":"object","required":["instrument"],"additionalProperties":false,
                   "properties":{
                     "instrument":{"type":"string","minLength":1,"maxLength":64},
                     "channel":{"type":"integer","minimum":1,"maximum":8}}}),
            Safety::ReadOnly,
            move |a| h.scpi_measure(s(&a, "instrument").unwrap_or(""), a.get("channel").and_then(Value::as_u64).unwrap_or(1) as u32).map_err(fail),
        )
        .device_arg("instrument"),
    );

    let h = host.clone();
    gw.register(ToolSpec::new(
        "read_ble_multimeter",
        "Latest reading (value, unit, AC/DC, mode, flags) from Bluetooth multimeters streaming in the Bench devices column. `device` optionally filters by name or address. Observes only.",
        json!({"type":"object","additionalProperties":false,"properties":{"device":{"type":"string","maxLength":64}}}),
        Safety::ReadOnly,
        move |a| h.ble_readings(s(&a, "device")).map_err(fail),
    ));

    let h = host.clone();
    gw.register(ToolSpec::new(
        "read_obd_pid",
        "Read live values from the vehicle connected in Lab tools → OBD-II. `pids` are keys such as rpm, speed, coolant_temp, intake_temp, maf, throttle, engine_load, fuel_level, module_voltage, or a key from the project's vehicle profile. Observes only.",
        json!({"type":"object","required":["pids"],"additionalProperties":false,
               "properties":{"pids":{"type":"array","minItems":1,"maxItems":16,"items":{"type":"string","minLength":1,"maxLength":48}}}}),
        Safety::ReadOnly,
        move |a| {
            let keys: Vec<String> = a.get("pids").and_then(Value::as_array).map(|v| v.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
            h.obd_read(&keys).map_err(fail)
        },
    ));

    let h = host.clone();
    gw.register(ToolSpec::new(
        "scan_vehicle_dtcs",
        "List the connected vehicle's confirmed, pending and permanent trouble codes with descriptions. Observes only.",
        json!({"type":"object","additionalProperties":false,"properties":{}}),
        Safety::ReadOnly,
        move |_| h.obd_codes().map_err(fail),
    ));

    let h = host.clone();
    gw.register(ToolSpec::new(
        "clear_vehicle_dtcs",
        "Clear the vehicle's trouble codes and turn off the check-engine light (OBD mode 04). Also resets the emissions readiness monitors. Needs the user's approval and is refused unless the vehicle reports 0 km/h.",
        json!({"type":"object","additionalProperties":false,"properties":{}}),
        Safety::StateChanging,
        move |_| h.obd_clear().map_err(fail),
    ));

    let h = host.clone();
    gw.register(
        ToolSpec::new(
            "set_power_supply",
            "Set a connected bench power supply's voltage and/or current limit, and/or switch its output on or off. Changes a physical output: needs the user's approval, a safety profile for the instrument in .maker/devices/<instrument>.json declaring max_voltage and max_current, and never runs unattended.",
            json!({"type":"object","required":["instrument"],"additionalProperties":false,
                   "properties":{
                     "instrument":{"type":"string","minLength":1,"maxLength":64},
                     "channel":{"type":"integer","minimum":1,"maximum":8},
                     "voltage":{"type":"number","minimum":0,"maximum":1000},
                     "current":{"type":"number","minimum":0,"maximum":100},
                     "output":{"type":"boolean"}}}),
            Safety::Actuating,
            move |a| {
                h.set_power_supply(
                    s(&a, "instrument").unwrap_or(""),
                    a.get("channel").and_then(Value::as_u64).unwrap_or(1) as u32,
                    a.get("voltage").and_then(Value::as_f64),
                    a.get("current").and_then(Value::as_f64),
                    a.get("output").and_then(Value::as_bool),
                )
                .map_err(fail)
            },
        )
        .device_arg("instrument")
        .limit("voltage", LimitKind::Voltage)
        .limit("current", LimitKind::Current),
    );

    let h = host.clone();
    gw.register(
        ToolSpec::new(
            "flash_firmware_binary",
            "Compile the project's configured sketch and upload it to the board on `port`. Overwrites the board's firmware: requires user approval. The serial monitor is released and reconnected automatically. To write a ready-made .bin/.hex/.elf file instead, use flash_firmware_file.",
            json!({"type":"object","required":["port"],"additionalProperties":false,
                   "properties":{
                     "port":{"type":"string","minLength":1,"maxLength":256},
                     "target_fqbn":{"type":"string","maxLength":128,"description":"Must match build.fqbn of the project"}}}),
            Safety::StateChanging,
            move |a| h.flash_firmware(s(&a, "port").unwrap_or(""), s(&a, "target_fqbn")).map_err(fail),
        )
        .device_arg("port"),
    );

    let h = host;
    gw.register(
        ToolSpec::new(
            "flash_firmware_file",
            "Write a firmware file from the project (.bin, .hex or .elf) to a target. via \"serial\": the project's board (build.fqbn) on the serial port in `target`, through arduino-cli; no address (the board's core decides). via \"probe\": a debug probe attached to the chip named in `target`, through probe-rs; a .bin needs `address`, .hex/.elf carry their own. Overwrites the target's firmware: requires user approval.",
            json!({"type":"object","required":["file","via","target"],"additionalProperties":false,
                   "properties":{
                     "file":{"type":"string","minLength":1,"maxLength":1024,"description":"Project-relative path of the .bin/.hex/.elf"},
                     "via":{"type":"string","enum":["serial","probe"]},
                     "target":{"type":"string","minLength":1,"maxLength":256,"description":"Serial port (via serial) or chip name (via probe)"},
                     "address":{"type":["string","integer"],"description":"Load address for a .bin with via probe, e.g. \"0x08000000\""}}}),
            Safety::StateChanging,
            move |a| {
                let root = h.project_root().map_err(fail)?;
                let policy = h.privacy_policy().map_err(fail)?;
                let f = FlashFile::from_args(&root, &policy, &a).map_err(|e| ToolError::InvalidArgs(vec![e]))?;
                h.flash_file(&f).map_err(fail)
            },
        )
        .device_arg("target"),
    );
}
