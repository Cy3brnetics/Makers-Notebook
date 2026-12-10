//! Capture readers: VCD (IEEE 1364), sigrok `.sr` (zip: `metadata` + `logic-1-N` chunks), CSV.

use crate::{Capture, LogicError, Result, MAX_SAMPLES};
use std::collections::HashMap;
use std::io::Read;

fn fmt(s: impl Into<String>) -> LogicError {
    LogicError::Format(s.into())
}

/// Parse "24 MHz", "500 kHz", "1000000", "1 GHz".
pub fn parse_rate(s: &str) -> Option<f64> {
    let t = s.trim();
    let (num, unit) = t.split_at(t.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(t.len()));
    let v: f64 = num.trim().parse().ok()?;
    let m = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "hz" => 1.0,
        "khz" => 1e3,
        "mhz" => 1e6,
        "ghz" => 1e9,
        _ => return None,
    };
    Some(v * m)
}

/// Read a capture by file name.
pub fn read(path: &str, bytes: &[u8]) -> Result<Capture> {
    let l = path.to_ascii_lowercase();
    if l.ends_with(".vcd") {
        vcd(std::str::from_utf8(bytes).map_err(|_| fmt("VCD is not UTF-8"))?)
    } else if l.ends_with(".sr") {
        sigrok(bytes)
    } else if l.ends_with(".csv") {
        csv(std::str::from_utf8(bytes).map_err(|_| fmt("CSV is not UTF-8"))?, None)
    } else {
        Err(fmt("open a .vcd, .sr or .csv capture"))
    }
}

/// VCD: single-bit wires only (vectors are skipped). The sample rate is the
/// timescale unless `$comment samplerate` says otherwise; value changes are
/// expanded to that rate.
pub fn vcd(text: &str) -> Result<Capture> {
    let mut timescale = 1e-9;
    let mut ids: HashMap<String, usize> = HashMap::new();
    let mut names: Vec<String> = Vec::new();
    let mut toks = text.split_ascii_whitespace().peekable();
    // Header
    while let Some(t) = toks.next() {
        match t {
            "$timescale" => {
                let mut spec = String::new();
                for x in toks.by_ref() {
                    if x == "$end" {
                        break;
                    }
                    spec.push_str(x);
                }
                let (n, u) = spec.split_at(spec.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(spec.len()));
                let n: f64 = n.parse().unwrap_or(1.0);
                let u = match u {
                    "s" => 1.0,
                    "ms" => 1e-3,
                    "us" => 1e-6,
                    "ns" => 1e-9,
                    "ps" => 1e-12,
                    "fs" => 1e-15,
                    _ => return Err(fmt(format!("unknown timescale unit {u}"))),
                };
                timescale = n * u;
            }
            "$var" => {
                let parts: Vec<&str> = toks.by_ref().take_while(|x| *x != "$end").collect();
                // $var wire 1 ! D0 $end
                if parts.len() >= 4 && parts[1] == "1" && !ids.contains_key(parts[2]) {
                    if names.len() >= 32 {
                        return Err(fmt("more than 32 single-bit signals"));
                    }
                    ids.insert(parts[2].to_string(), names.len());
                    names.push(parts[3].to_string());
                }
            }
            "$enddefinitions" => {
                for x in toks.by_ref() {
                    if x == "$end" {
                        break;
                    }
                }
                break;
            }
            _ if t.starts_with('$') => {
                for x in toks.by_ref() {
                    if x == "$end" {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    if names.is_empty() {
        return Err(fmt("no single-bit signals in this VCD"));
    }
    // Body: #time and value changes.
    let mut changes: Vec<(u64, u32)> = Vec::new(); // (time, mask after)
    let mut cur: u32 = 0;
    let mut t_now: u64 = 0;
    let mut have_t = false;
    while let Some(t) = toks.next() {
        if let Some(rest) = t.strip_prefix('#') {
            let nt: u64 = rest.parse().map_err(|_| fmt(format!("bad time {t}")))?;
            if have_t {
                changes.push((t_now, cur));
            }
            t_now = nt;
            have_t = true;
        } else if t.starts_with('$') {
            // $dumpvars etc.: values inside are ordinary changes; skip the keyword.
            continue;
        } else if let Some(first) = t.chars().next() {
            let (val, id) = match first {
                '0' | '1' | 'x' | 'X' | 'z' | 'Z' => (first, &t[1..]),
                'b' | 'B' | 'r' | 'R' => {
                    toks.next();
                    continue;
                }
                _ => continue,
            };
            if let Some(&ch) = ids.get(id) {
                if val == '1' {
                    cur |= 1 << ch;
                } else {
                    cur &= !(1 << ch);
                }
            }
        }
    }
    changes.push((t_now, cur));
    // checked: a timestamp near u64::MAX overflowed here (found by fuzzing).
    let end = changes.last().map(|c| c.0).unwrap_or(0).checked_add(1).ok_or_else(|| fmt("VCD timestamp out of range"))?;
    // Expand: one sample per timescale unit. Guard the size.
    if end as usize > MAX_SAMPLES {
        return Err(fmt(format!("{end} samples at the VCD timescale is too many")));
    }
    let mut samples = vec![0u32; end as usize];
    let mut idx = 0usize;
    let mut level = 0u32;
    for (t, mask) in changes {
        let t = t as usize;
        while idx < t.min(samples.len()) {
            samples[idx] = level;
            idx += 1;
        }
        level = mask;
    }
    while idx < samples.len() {
        samples[idx] = level;
        idx += 1;
    }
    Ok(Capture { samplerate: 1.0 / timescale, channels: names, samples })
}

/// sigrok session file (version 2).
pub fn sigrok(bytes: &[u8]) -> Result<Capture> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;
    let mut meta = String::new();
    // Every read from the zip is capped: a small .sr can inflate to
    // gigabytes (a zip bomb) before the sample limit is ever checked.
    z.by_name("metadata").map_err(|_| fmt("not a sigrok session (no metadata)"))?.take(1 << 20).read_to_string(&mut meta)?;
    let mut rate = None;
    let mut unitsize = 1usize;
    let mut probes: Vec<(usize, String)> = Vec::new();
    let mut capturefile = "logic-1".to_string();
    for line in meta.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "samplerate" => rate = parse_rate(v),
            "unitsize" => unitsize = v.parse().unwrap_or(1),
            "capturefile" => capturefile = v.to_string(),
            _ if k.starts_with("probe") => {
                if let Ok(n) = k[5..].parse::<usize>() {
                    probes.push((n, v.to_string()));
                }
            }
            _ => {}
        }
    }
    if !(1..=4).contains(&unitsize) {
        return Err(fmt(format!("unitsize {unitsize} (at most 32 channels supported)")));
    }
    probes.sort();
    let mut chunks: Vec<(usize, String)> = (0..z.len())
        .filter_map(|i| z.by_index(i).ok().map(|f| f.name().to_string()))
        .filter_map(|n| {
            let num = if n == capturefile { Some(0) } else { n.strip_prefix(&format!("{capturefile}-")).and_then(|r| r.parse().ok()) };
            num.map(|k| (k, n))
        })
        .collect();
    chunks.sort();
    let mut samples = Vec::new();
    for (_, name) in chunks {
        let mut buf = Vec::new();
        let budget = ((MAX_SAMPLES - samples.len()) * unitsize + 1) as u64;
        z.by_name(&name)?.take(budget).read_to_end(&mut buf)?;
        for c in buf.chunks_exact(unitsize) {
            let mut v = 0u32;
            for (i, b) in c.iter().enumerate() {
                v |= (*b as u32) << (8 * i);
            }
            samples.push(v);
        }
        if samples.len() > MAX_SAMPLES {
            return Err(fmt("capture too long"));
        }
    }
    let channels = if probes.is_empty() { (0..unitsize * 8).map(|i| format!("D{i}")).collect() } else { probes.into_iter().map(|(_, n)| n).collect() };
    Ok(Capture { samplerate: rate.ok_or_else(|| fmt("no samplerate in metadata"))?, channels, samples })
}

/// CSV: a header row of channel names, one row of 0/1 per sample. An optional
/// first column named `time`/`t`/`seconds` gives the rate (from its first two
/// rows); otherwise `rate` must be given.
pub fn csv(text: &str, rate: Option<f64>) -> Result<Capture> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty() && !l.starts_with(';') && !l.starts_with('#'));
    let head: Vec<String> = lines.next().ok_or_else(|| fmt("empty CSV"))?.split(',').map(|s| s.trim().trim_matches('"').to_string()).collect();
    let timed = head.first().is_some_and(|h| matches!(h.to_ascii_lowercase().as_str(), "time" | "t" | "seconds" | "time [s]" | "time(s)"));
    let names: Vec<String> = head.iter().skip(timed as usize).cloned().collect();
    if names.is_empty() || names.len() > 32 {
        return Err(fmt("CSV needs 1–32 channel columns"));
    }
    let mut samples = Vec::new();
    let mut times = Vec::new();
    for l in lines {
        let cells: Vec<&str> = l.split(',').map(str::trim).collect();
        if timed {
            times.push(cells.first().and_then(|c| c.parse::<f64>().ok()).unwrap_or(0.0));
        }
        let mut v = 0u32;
        for (i, c) in cells.iter().skip(timed as usize).enumerate().take(32) {
            if matches!(*c, "1" | "1.0" | "H" | "high" | "true") {
                v |= 1 << i;
            }
        }
        samples.push(v);
        if samples.len() > MAX_SAMPLES {
            return Err(fmt("capture too long"));
        }
    }
    let samplerate = match (timed, rate) {
        (_, Some(r)) => r,
        (true, None) if times.len() >= 2 && times[1] > times[0] => 1.0 / (times[1] - times[0]),
        _ => return Err(fmt("CSV has no time column; give the sample rate")),
    };
    Ok(Capture { samplerate, channels: names, samples })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates() {
        assert_eq!(parse_rate("24 MHz"), Some(24e6));
        assert_eq!(parse_rate("500 kHz"), Some(5e5));
        assert_eq!(parse_rate("1000"), Some(1000.0));
        assert_eq!(parse_rate("fast"), None);
    }

    #[test]
    fn reads_vcd() {
        let v = "$timescale 1 us $end\n$scope module top $end\n$var wire 1 ! SDA $end\n$var wire 1 \" SCL $end\n$var wire 8 # bus $end\n$upscope $end\n$enddefinitions $end\n$dumpvars\n1!\n1\"\nb00000000 #\n$end\n#0\n#5\n0!\n#10\n0\"\n#12\n";
        let c = vcd(v).unwrap();
        assert_eq!(c.channels, ["SDA", "SCL"]);
        assert_eq!(c.samplerate, 1e6);
        assert_eq!(c.len(), 13);
        assert!(c.bit(4, 0) && !c.bit(5, 0));
        assert!(c.bit(9, 1) && !c.bit(10, 1));
        assert_eq!(c.edges(0, 10), (true, vec![5], false));
    }

    #[test]
    fn reads_sigrok_session() {
        use std::io::Write;
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            let o = zip::write::SimpleFileOptions::default();
            z.start_file("version", o).unwrap();
            z.write_all(b"2").unwrap();
            z.start_file("metadata", o).unwrap();
            z.write_all(b"[global]\nsigrok version=0.5.2\n\n[device 1]\ncapturefile=logic-1\ntotal probes=2\nsamplerate=1 MHz\ntotal analog=0\nprobe1=CLK\nprobe2=DATA\nunitsize=1\n").unwrap();
            z.start_file("logic-1-1", o).unwrap();
            z.write_all(&[0, 1, 3, 2]).unwrap();
            z.start_file("logic-1-2", o).unwrap();
            z.write_all(&[0, 1]).unwrap();
            z.finish().unwrap();
        }
        let c = sigrok(buf.get_ref()).unwrap();
        assert_eq!(c.channels, ["CLK", "DATA"]);
        assert_eq!(c.samples, [0, 1, 3, 2, 0, 1]);
        assert_eq!(c.samplerate, 1e6);
    }

    #[test]
    fn reads_csv() {
        let c = csv("Time [s],TX,RX\n0,1,0\n0.000001,0,0\n0.000002,0,1\n", None).unwrap();
        assert_eq!(c.channels, ["TX", "RX"]);
        assert!((c.samplerate - 1e6).abs() < 1.0);
        assert_eq!(c.samples, [1, 0, 2]);
        assert!(csv("A,B\n1,0\n", None).is_err());
        assert_eq!(csv("A,B\n1,0\n", Some(100.0)).unwrap().samplerate, 100.0);
    }
}
