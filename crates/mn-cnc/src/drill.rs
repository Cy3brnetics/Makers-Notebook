//! Excellon drill files (KiCad and others) → drilling G-code, one tool at a
//! time with a pause (M0) for the tool change.

use crate::num;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Drills {
    /// tool number → (diameter mm, holes)
    pub tools: BTreeMap<u32, (f64, Vec<(f64, f64)>)>,
}

pub fn parse(text: &str) -> Result<Drills, String> {
    let mut inch = false;
    let mut lz = true; // leading zeros kept (trailing suppressed)
    let (mut int_digits, mut dec_digits) = (3usize, 3usize);
    let mut tools: BTreeMap<u32, (f64, Vec<(f64, f64)>)> = BTreeMap::new();
    let mut cur: Option<u32> = None;
    let (mut x, mut y) = (0.0, 0.0);
    let mut in_header = true;
    for raw in text.lines() {
        let l = raw.trim();
        if l.is_empty() || l.starts_with(';') {
            if let Some(f) = l.strip_prefix(";FORMAT={").and_then(|r| r.split_once('}')) {
                // ;FORMAT={3:3/ absolute / metric / decimal}
                if let Some((a, b)) = f.0.split_once(':') {
                    int_digits = a.trim().parse().unwrap_or(3);
                    dec_digits = b.split('/').next().unwrap_or("3").trim().parse().unwrap_or(3);
                }
            }
            continue;
        }
        if l.starts_with("INCH") {
            inch = true;
            lz = !l.contains("TZ");
            (int_digits, dec_digits) = (2, 4);
            continue;
        }
        if l.starts_with("METRIC") {
            inch = false;
            lz = !l.contains("TZ");
            if let Some(f) = l.split(',').find(|p| p.contains('.')) {
                let (a, b) = f.split_once('.').unwrap();
                (int_digits, dec_digits) = (a.len(), b.len());
            }
            continue;
        }
        if l == "%" || l == "M95" {
            in_header = false;
            continue;
        }
        if l == "M30" || l == "M00" {
            break;
        }
        if let Some(body) = l.strip_prefix('T') {
            let n_end = body.find(|c: char| !c.is_ascii_digit()).unwrap_or(body.len());
            let n: u32 = body[..n_end].parse().map_err(|_| format!("bad tool line {l}"))?;
            if let Some(c) = body[n_end..].strip_prefix('C') {
                let d: f64 = c.split(|ch: char| ch.is_ascii_alphabetic()).next().unwrap_or("").parse().map_err(|_| format!("bad tool size {l}"))?;
                tools.entry(n).or_insert((0.0, Vec::new())).0 = if inch { d * 25.4 } else { d };
            } else if n > 0 {
                cur = Some(n);
                tools.entry(n).or_insert((0.0, Vec::new()));
            }
            continue;
        }
        if !in_header || l.starts_with('X') || l.starts_with('Y') {
            let coord = |c: char| -> Option<f64> {
                let i = l.find(c)?;
                let rest = &l[i + 1..];
                let end = rest.find(|ch: char| ch.is_ascii_alphabetic()).unwrap_or(rest.len());
                let s = &rest[..end];
                let v = if s.contains('.') {
                    s.parse().ok()?
                } else {
                    let neg = s.starts_with('-');
                    let d = s.trim_start_matches(['-', '+']);
                    let total = int_digits + dec_digits;
                    let padded = if lz { format!("{d:0<total$}") } else { format!("{d:0>total$}") };
                    let v: f64 = padded.parse::<f64>().ok()? / 10f64.powi(dec_digits as i32);
                    if neg { -v } else { v }
                };
                Some(if inch { v * 25.4 } else { v })
            };
            let (nx, ny) = (coord('X'), coord('Y'));
            if nx.is_some() || ny.is_some() {
                x = nx.unwrap_or(x);
                y = ny.unwrap_or(y);
                let t = cur.ok_or("hole before any tool was selected")?;
                tools.get_mut(&t).unwrap().1.push((x, y));
            }
        }
    }
    tools.retain(|_, (_, h)| !h.is_empty());
    if tools.is_empty() {
        return Err("no holes found".into());
    }
    Ok(Drills { tools })
}

pub struct DrillParams {
    pub safe_z: f64,
    pub depth: f64,
    pub plunge: f64,
    pub rpm: f64,
}

pub fn gcode(d: &Drills, p: &DrillParams) -> String {
    let mut g = vec!["; Maker's Notebook drilling".to_string(), "G21 G90".into(), format!("G0 Z{}", num(p.safe_z))];
    for (t, (dia, holes)) in &d.tools {
        g.push(format!("(Tool T{t}: {} mm drill, {} holes)", num(*dia), holes.len()));
        g.push(format!("M5\nM0 (insert {} mm drill, then resume)", num(*dia)));
        g.push(format!("M3 S{}", num(p.rpm)));
        g.push("G4 P2".into());
        // Nearest-next hole order.
        let mut todo = holes.clone();
        let mut at = (0.0, 0.0);
        while !todo.is_empty() {
            let k = (0..todo.len()).min_by(|&a, &b| ((todo[a].0 - at.0).hypot(todo[a].1 - at.1)).total_cmp(&(todo[b].0 - at.0).hypot(todo[b].1 - at.1))).unwrap();
            let h = todo.swap_remove(k);
            g.push(format!("G0 X{} Y{}", num(h.0), num(h.1)));
            g.push(format!("G1 Z{} F{}", num(-p.depth.abs()), num(p.plunge)));
            g.push(format!("G0 Z{}", num(p.safe_z)));
            at = h;
        }
    }
    g.push("M5".into());
    g.push("G0 X0 Y0".into());
    g.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kicad_decimal_and_integer_formats() {
        let kicad = "M48\n; DRILL file {KiCad 8.0} date 2026-11-14\n;FORMAT={-:-/ absolute / metric / decimal}\nFMAT,2\nMETRIC\nT1C0.800\nT2C1.000\n%\nG90\nG05\nT1\nX10.0Y20.0\nX15.5Y20.0\nT2\nX30.0Y-5.0\nM30\n";
        let d = parse(kicad).unwrap();
        assert_eq!(d.tools[&1], (0.8, vec![(10.0, 20.0), (15.5, 20.0)]));
        assert_eq!(d.tools[&2].1, [(30.0, -5.0)]);
        let inch = "M48\nINCH,LZ\nT1C0.0320\n%\nT1\nX010000Y005000\nM30\n";
        let d = parse(inch).unwrap();
        assert!((d.tools[&1].0 - 0.8128).abs() < 1e-9);
        assert!((d.tools[&1].1[0].0 - 25.4).abs() < 1e-9 && (d.tools[&1].1[0].1 - 12.7).abs() < 1e-9);
        let g = gcode(&parse(kicad).unwrap(), &DrillParams { safe_z: 2.0, depth: 1.8, plunge: 60.0, rpm: 10000.0 });
        assert_eq!(g.matches("M0 (insert").count(), 2);
        assert_eq!(g.matches("G1 Z-1.8 F60").count(), 3);
        assert!(parse("M48\n%\nM30\n").is_err());
    }
}
