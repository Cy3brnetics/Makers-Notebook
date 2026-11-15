//! Simulation bridges (roadmap Phase 13): run firmware without hardware.
//!
//! - **Wokwi** (`wokwi-cli`, a cloud simulator): needs `wokwi.toml` and
//!   `diagram.json` beside the firmware, and an API token in
//!   `WOKWI_CLI_TOKEN`. The CLI prints the simulated serial output and can
//!   assert on it (`--expect-text`, `--timeout`), for CI-style checks.
//! - **Renode** (Antmicro, MIT, runs locally): a `.resc` script creates the
//!   machine, loads the ELF and exposes the board's UART on a local TCP
//!   socket that the app reads.
//!
//! Both run as separate programs; their output becomes ordinary serial-monitor
//! lines. Nothing here touches real hardware.

use serde::Serialize;
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(String),
}
pub type Result<T> = std::result::Result<T, Error>;

pub mod wokwi {
    use super::*;

    /// Boards with a ready-made diagram (Wokwi part names).
    pub const BOARDS: &[(&str, &str)] = &[
        ("wokwi-arduino-uno", "Arduino Uno"),
        ("wokwi-arduino-nano", "Arduino Nano"),
        ("wokwi-arduino-mega", "Arduino Mega"),
        ("board-esp32-devkit-c-v4", "ESP32 DevKitC"),
        ("board-esp32-s3-devkitc-1", "ESP32-S3 DevKitC"),
        ("wokwi-pi-pico", "Raspberry Pi Pico"),
    ];

    fn toml_str(s: &str) -> String {
        format!("'{}'", s.replace('\'', ""))
    }

    /// `wokwi.toml`. Paths are relative to the simulation folder.
    pub fn toml(firmware: &str, elf: Option<&str>) -> String {
        let mut t = format!("[wokwi]\nversion = 1\nfirmware = {}\n", toml_str(firmware));
        if let Some(e) = elf {
            t.push_str(&format!("elf = {}\n", toml_str(e)));
        }
        t
    }

    /// A minimal `diagram.json`: the board with its serial port wired to
    /// Wokwi's serial monitor.
    pub fn diagram(board: &str) -> Result<String> {
        if !BOARDS.iter().any(|b| b.0 == board) {
            return Err(Error::Invalid(format!("unknown Wokwi board {board}")));
        }
        let (tx, rx) = if board.contains("esp32") { ("TX", "RX") } else if board == "wokwi-pi-pico" { ("GP0", "GP1") } else { ("TX", "RX") };
        Ok(serde_json::to_string_pretty(&serde_json::json!({
            "version": 1,
            "author": "Maker's Notebook",
            "editor": "wokwi",
            "parts": [{ "type": board, "id": "board", "top": 0, "left": 0, "attrs": {} }],
            "connections": [[format!("board:{tx}"), "$serialMonitor:RX", "", []], [format!("board:{rx}"), "$serialMonitor:TX", "", []]],
            "serialMonitor": { "display": "never" },
        }))
        .expect("diagram serializes"))
    }

    /// Arguments for `wokwi-cli` run in `dir`.
    pub fn args(dir: &Path, timeout_ms: u64, expect: Option<&str>) -> Vec<String> {
        let mut a = vec![dir.to_string_lossy().into_owned(), "--timeout".into(), timeout_ms.to_string()];
        if let Some(x) = expect.filter(|x| !x.is_empty()) {
            a.extend(["--expect-text".into(), x.to_string()]);
        }
        a
    }
}

pub mod renode {
    use super::*;

    #[derive(Debug, Clone, Copy, Serialize)]
    pub struct Platform {
        pub id: &'static str,
        pub name: &'static str,
        /// Platform description shipped with Renode.
        pub repl: &'static str,
        /// The UART the firmware prints on.
        pub uart: &'static str,
    }

    pub const PLATFORMS: &[Platform] = &[
        Platform { id: "stm32f4_discovery", name: "STM32F4 Discovery", repl: "platforms/boards/stm32f4_discovery-kit.repl", uart: "sysbus.usart2" },
        Platform { id: "nrf52840dk", name: "nRF52840 DK", repl: "platforms/boards/nrf52840dk_nrf52840.repl", uart: "sysbus.uart0" },
        Platform { id: "arduino_nano_33_ble", name: "Arduino Nano 33 BLE", repl: "platforms/boards/arduino_nano_33_ble.repl", uart: "sysbus.uart0" },
        Platform { id: "hifive1", name: "SiFive HiFive1", repl: "platforms/cpus/sifive-fe310.repl", uart: "sysbus.uart0" },
        Platform { id: "stm32f746g_disco", name: "STM32F746G Discovery", repl: "platforms/boards/stm32f7_discovery-bb.repl", uart: "sysbus.usart1" },
    ];

    pub fn platform(id: &str) -> Result<&'static Platform> {
        PLATFORMS.iter().find(|p| p.id == id).ok_or_else(|| Error::Invalid(format!("unknown Renode platform {id}")))
    }

    /// A Renode script: one machine, the ELF loaded, the UART on a TCP socket.
    /// Paths may not contain spaces or quotes (Renode's `@path` syntax).
    pub fn script(p: &Platform, elf: &Path, port: u16) -> Result<String> {
        let e = elf.to_string_lossy();
        if e.contains(char::is_whitespace) || e.contains(['"', '\'', ';']) {
            return Err(Error::Invalid("the ELF path can't contain spaces or quotes for Renode; move the build output".into()));
        }
        Ok(format!(
            "using sysbus\nmach create \"mn\"\nmachine LoadPlatformDescription @{repl}\nsysbus LoadELF @{e}\nemulation CreateServerSocketTerminal {port} \"mnterm\" false\nconnector Connect {uart} mnterm\nstart\n",
            repl = p.repl,
            uart = p.uart
        ))
    }

    /// Arguments for a headless Renode running `script`.
    pub fn args(script: &Path) -> Vec<String> {
        vec!["--disable-xwt".into(), "--console".into(), "--plain".into(), script.to_string_lossy().into_owned()]
    }
}

/// Split a byte stream into lines (UART output), keeping a partial tail.
#[derive(Default)]
pub struct Lines {
    buf: Vec<u8>,
}

impl Lines {
    pub fn push(&mut self, data: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(data);
        let mut out = Vec::new();
        while let Some(i) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=i).collect();
            out.push(String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']).to_string());
        }
        if self.buf.len() > 4096 {
            out.push(String::from_utf8_lossy(&std::mem::take(&mut self.buf)).into_owned());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wokwi_files() {
        assert_eq!(wokwi::toml("build/fw.hex", Some("build/fw.elf")), "[wokwi]\nversion = 1\nfirmware = 'build/fw.hex'\nelf = 'build/fw.elf'\n");
        let d: serde_json::Value = serde_json::from_str(&wokwi::diagram("wokwi-arduino-uno").unwrap()).unwrap();
        assert_eq!(d["parts"][0]["type"], "wokwi-arduino-uno");
        assert_eq!(d["connections"][0][1], "$serialMonitor:RX");
        assert!(wokwi::diagram("toaster").is_err());
        assert_eq!(wokwi::args(Path::new("/p/sim"), 5000, Some("ready")), ["/p/sim", "--timeout", "5000", "--expect-text", "ready"]);
    }

    #[test]
    fn renode_script() {
        let p = renode::platform("stm32f4_discovery").unwrap();
        let s = renode::script(p, Path::new("/b/fw.elf"), 3456).unwrap();
        assert!(s.contains("sysbus LoadELF @/b/fw.elf") && s.contains("CreateServerSocketTerminal 3456") && s.contains("connector Connect sysbus.usart2 mnterm"));
        assert!(renode::script(p, Path::new("/my build/fw.elf"), 1).is_err());
        assert!(renode::platform("nope").is_err());
    }

    #[test]
    fn line_splitting() {
        let mut l = Lines::default();
        assert_eq!(l.push(b"he"), Vec::<String>::new());
        assert_eq!(l.push(b"llo\r\nwor"), vec!["hello"]);
        assert_eq!(l.push(b"ld\n"), vec!["world"]);
    }
}
