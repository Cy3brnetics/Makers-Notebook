//! The codeplug model and radio capability profiles.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Channel {
    pub number: u32,
    pub name: String,
    /// Receive frequency, Hz.
    pub rx_hz: u64,
    /// "", "+", "-", "split", "off" (receive only)
    #[serde(default)]
    pub duplex: String,
    /// Offset (for +/−) or the transmit frequency (for split), Hz.
    #[serde(default)]
    pub offset_hz: u64,
    /// "FM", "NFM", "AM", "DMR", "DV"…
    #[serde(default = "fm")]
    pub mode: String,
    /// CTCSS Hz on transmit / receive.
    #[serde(default)]
    pub tx_tone: Option<f32>,
    #[serde(default)]
    pub rx_tone: Option<f32>,
    /// DCS code (octal digits as written, e.g. 23).
    #[serde(default)]
    pub dcs: Option<u16>,
    #[serde(default)]
    pub power: String,
    #[serde(default)]
    pub skip: bool,
    #[serde(default)]
    pub comment: String,
}

fn fm() -> String {
    "FM".into()
}

impl Channel {
    pub fn tx_hz(&self) -> Option<u64> {
        match self.duplex.as_str() {
            "+" => Some(self.rx_hz + self.offset_hz),
            "-" => self.rx_hz.checked_sub(self.offset_hz),
            "split" => Some(self.offset_hz),
            "off" => None,
            _ => Some(self.rx_hz),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Codeplug {
    pub format: u32,
    pub name: String,
    #[serde(default)]
    pub radio: String,
    pub channels: Vec<Channel>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Profile {
    pub id: &'static str,
    pub name: &'static str,
    pub channels: u32,
    pub name_len: usize,
    /// Transmit bands (Hz).
    pub tx: &'static [(u64, u64)],
    /// Receive bands (Hz).
    pub rx: &'static [(u64, u64)],
    pub modes: &'static [&'static str],
}

pub const PROFILES: &[Profile] = &[
    Profile { id: "baofeng-uv5r", name: "Baofeng UV-5R", channels: 128, name_len: 7, tx: &[(136_000_000, 174_000_000), (400_000_000, 520_000_000)], rx: &[(65_000_000, 108_000_000), (136_000_000, 174_000_000), (400_000_000, 520_000_000)], modes: &["FM", "NFM"] },
    Profile { id: "quansheng-uvk5", name: "Quansheng UV-K5 (stock)", channels: 200, name_len: 10, tx: &[(136_000_000, 174_000_000), (400_000_000, 470_000_000)], rx: &[(50_000_000, 600_000_000)], modes: &["FM", "NFM", "AM"] },
    Profile { id: "anytone-d878", name: "AnyTone AT-D878UV", channels: 4000, name_len: 16, tx: &[(144_000_000, 148_000_000), (420_000_000, 450_000_000)], rx: &[(136_000_000, 174_000_000), (400_000_000, 480_000_000)], modes: &["FM", "NFM", "DMR"] },
    Profile { id: "yaesu-ft60", name: "Yaesu FT-60R", channels: 1000, name_len: 6, tx: &[(144_000_000, 148_000_000), (430_000_000, 450_000_000)], rx: &[(108_000_000, 520_000_000)], modes: &["FM", "NFM", "AM"] },
    Profile { id: "tyt-md380", name: "TYT MD-380 (UHF)", channels: 1000, name_len: 16, tx: &[(400_000_000, 480_000_000)], rx: &[(400_000_000, 480_000_000)], modes: &["FM", "NFM", "DMR"] },
];

pub const CTCSS: [f32; 50] = [
    67.0, 69.3, 71.9, 74.4, 77.0, 79.7, 82.5, 85.4, 88.5, 91.5, 94.8, 97.4, 100.0, 103.5, 107.2, 110.9, 114.8, 118.8, 123.0, 127.3, 131.8, 136.5, 141.3, 146.2, 150.0, 151.4, 156.7, 159.8, 162.2, 165.5, 167.9, 171.3, 173.8, 177.3, 179.9, 183.5, 186.2, 189.9, 192.8, 196.6, 199.5, 203.5, 206.5, 210.7, 218.1, 225.7, 229.1, 233.6, 241.8, 250.3,
];

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Issue {
    pub channel: u32,
    pub level: &'static str, // "error" (won't fit) or "warn" (changed on migration)
    pub message: String,
}

fn in_bands(f: u64, b: &[(u64, u64)]) -> bool {
    b.iter().any(|(a, z)| f >= *a && f <= *z)
}

/// Problems with channels on their own (any radio).
pub fn validate(cp: &Codeplug) -> Vec<Issue> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for c in &cp.channels {
        let mut e = |m: String| out.push(Issue { channel: c.number, level: "error", message: m });
        if !seen.insert(c.number) {
            e("duplicate channel number".into());
        }
        if c.rx_hz < 1_000_000 || c.rx_hz > 3_000_000_000 {
            e(format!("receive frequency {} Hz is out of range", c.rx_hz));
        }
        if !["", "+", "-", "split", "off"].contains(&c.duplex.as_str()) {
            e(format!("unknown duplex \"{}\"", c.duplex));
        }
        for t in [c.tx_tone, c.rx_tone].into_iter().flatten() {
            if !CTCSS.iter().any(|x| (x - t).abs() < 0.05) {
                e(format!("{t} Hz is not a standard CTCSS tone"));
            }
        }
        if let Some(d) = c.dcs {
            if d.to_string().chars().any(|ch| ch > '7') {
                e(format!("DCS {d} is not octal"));
            }
        }
    }
    out
}

/// Check (and optionally clamp) a codeplug for a target radio: channel count,
/// name length, transmit/receive bands and modes. Returns the adjusted copy and the issues.
pub fn migrate(cp: &Codeplug, p: &Profile) -> (Codeplug, Vec<Issue>) {
    let mut out = cp.clone();
    out.radio = p.id.into();
    let mut issues = Vec::new();
    out.channels.retain(|c| {
        if c.number < 1 || c.number > p.channels {
            issues.push(Issue { channel: c.number, level: "error", message: format!("{} has channels 1–{}; dropped", p.name, p.channels) });
            false
        } else if !in_bands(c.rx_hz, p.rx) {
            issues.push(Issue { channel: c.number, level: "error", message: format!("{:.4} MHz is outside the {}'s receive range; dropped", c.rx_hz as f64 / 1e6, p.name) });
            false
        } else {
            true
        }
    });
    for c in out.channels.iter_mut() {
        if c.name.chars().count() > p.name_len {
            let short: String = c.name.chars().take(p.name_len).collect();
            issues.push(Issue { channel: c.number, level: "warn", message: format!("name \"{}\" shortened to \"{short}\"", c.name) });
            c.name = short;
        }
        if let Some(tx) = c.tx_hz() {
            if !in_bands(tx, p.tx) {
                issues.push(Issue { channel: c.number, level: "warn", message: format!("transmit {:.4} MHz is outside the {}'s transmit range; set to receive only", tx as f64 / 1e6, p.name) });
                c.duplex = "off".into();
            }
        }
        if !p.modes.iter().any(|m| m.eq_ignore_ascii_case(&c.mode)) {
            let to = if p.modes.contains(&"FM") { "FM" } else { p.modes[0] };
            issues.push(Issue { channel: c.number, level: "warn", message: format!("mode {} not supported; using {to}", c.mode) });
            c.mode = to.into();
        }
    }
    (out, issues)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(n: u32, name: &str, mhz: f64, duplex: &str, off_mhz: f64) -> Channel {
        Channel { number: n, name: name.into(), rx_hz: (mhz * 1e6).round() as u64, duplex: duplex.into(), offset_hz: (off_mhz * 1e6).round() as u64, mode: "FM".into(), ..Default::default() }
    }

    #[test]
    fn tx_frequency_and_validation() {
        assert_eq!(ch(1, "R", 145.6, "-", 0.6).tx_hz(), Some(145_000_000));
        assert_eq!(ch(1, "R", 439.0, "+", 5.0).tx_hz(), Some(444_000_000));
        assert_eq!(ch(1, "S", 145.0, "split", 435.0).tx_hz(), Some(435_000_000));
        let mut bad = ch(2, "x", 145.0, "", 0.0);
        bad.tx_tone = Some(100.1);
        bad.dcs = Some(89);
        let cp = Codeplug { format: 1, name: "t".into(), radio: "".into(), channels: vec![ch(2, "a", 145.0, "", 0.0), bad] };
        let v = validate(&cp);
        assert_eq!(v.len(), 3, "{v:?}"); // duplicate number, tone, DCS
    }

    #[test]
    fn migration_clamps_to_the_radio() {
        let mut air = ch(3, "Airport tower", 118.1, "", 0.0);
        air.mode = "AM".into();
        let mut dmr = ch(4, "DMR rptr", 439.5, "-", 7.6);
        dmr.mode = "DMR".into();
        let cp = Codeplug { format: 1, name: "t".into(), radio: "".into(), channels: vec![ch(1, "Calling 2m", 146.52, "", 0.0), ch(2, "Marine 16", 156.8, "", 0.0), air, dmr, ch(300, "Far", 145.0, "", 0.0)] };
        let p = PROFILES.iter().find(|p| p.id == "baofeng-uv5r").unwrap();
        let (out, issues) = migrate(&cp, p);
        assert_eq!(out.channels.iter().map(|c| c.number).collect::<Vec<_>>(), [1, 2, 4]); // airband (rx) and #300 dropped
        assert_eq!(out.channels[0].name, "Calling");
        assert_eq!(out.channels[2].mode, "FM");
        // Marine 156.8 MHz is inside 136–174, so it stays transmit-capable on this radio.
        assert_eq!(out.channels[1].duplex, "");
        assert!(issues.iter().any(|i| i.channel == 300 && i.level == "error"));
        let ft = PROFILES.iter().find(|p| p.id == "yaesu-ft60").unwrap();
        let (out2, _) = migrate(&cp, ft);
        assert_eq!(out2.channels.iter().find(|c| c.number == 2).unwrap().duplex, "off", "marine is outside the FT-60's amateur TX bands");
    }
}
