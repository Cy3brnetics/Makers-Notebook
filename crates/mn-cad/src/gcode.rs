//! G-code toolpaths for the layer inspector, slicer header metadata, and a
//! print-volume check. Time is a rough feed-rate estimate (no acceleration);
//! slicer header values are reported separately when present.

mod arc;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Layer {
    pub z: f32,
    /// Extrusion segments: x1,y1,z1,x2,y2,z2 per segment.
    #[serde(skip)]
    pub extrude: Vec<f32>,
    #[serde(skip)]
    pub travel: Vec<f32>,
    /// One sample per rendered extrusion segment. NaN denotes unavailable data.
    #[serde(skip)]
    pub speed: Vec<f32>,
    #[serde(skip)]
    pub flow: Vec<f32>,
    #[serde(skip)]
    pub retractions: Vec<f32>,
    pub extrude_mm: f64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Toolpath {
    pub layers: Vec<Layer>,
    /// Bounding box of extrusion moves only.
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub filament_mm: f64,
    pub estimated_s: f64,
    /// `; key = value` / `;KEY:value` header comments from the slicer.
    pub metadata: BTreeMap<String, String>,
    pub moves: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Bed {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// True for delta/center-origin machines (bed spans -x/2..x/2).
    #[serde(default)]
    pub origin_center: bool,
}

impl Default for Bed {
    fn default() -> Self {
        Bed { x: 220.0, y: 220.0, z: 250.0, origin_center: false }
    }
}

// G-code words can be adjacent. E always introduces an extruder word.
fn words(code: &str) -> Vec<(char, f64)> {
    let mut result = Vec::new();
    let mut chars = code.char_indices().peekable();
    while let Some((_, letter)) = chars.next() {
        if letter == '(' {
            for (_, c) in chars.by_ref() {
                if c == ')' { break; }
            }
        } else if letter == '*' {
            break;
        } else if letter.is_ascii_alphabetic() {
            let start = chars.peek().map_or(code.len(), |&(i, _)| i);
            while chars.next_if(|&(_, c)| c.is_ascii_digit() || matches!(c, '+' | '-' | '.')).is_some() {}
            let stop = chars.peek().map_or(code.len(), |&(i, _)| i);
            let value = code[start..stop].parse::<f64>().unwrap_or(f64::NAN);
            result.push((letter.to_ascii_uppercase(), value));
        }
    }
    result
}

fn mark_retraction(layers: &mut [Layer], current: Option<usize>, pending: &mut Vec<f32>, start: [f64; 3]) {
    let markers = current.map_or(pending, |i| &mut layers[i].retractions);
    markers.extend(start.map(|v| v as f32));
}

pub fn parse(text: &str) -> Toolpath {
    let mut tp = Toolpath { min: [f32::INFINITY; 3], max: [f32::NEG_INFINITY; 3], ..Default::default() };
    let (mut x, mut y, mut z, mut e) = (0f64, 0f64, 0f64, 0f64);
    let mut feed = 1500.0f64; // mm/min
    let (mut abs_xyz, mut abs_e, mut inch) = (true, true, false);
    // Slicers can place the configuration after the last motion block.
    let diameter = text.lines().filter_map(|line| {
        let (key, value) = line.trim().strip_prefix(';')?.trim().split_once('=')?;
        (key.trim() == "filament_diameter").then(|| value.trim())
    }).next().and_then(|value| value.parse::<f64>().ok())
        .filter(|d| d.is_finite() && *d > 0.0);
    let area = diameter.map(|d| std::f64::consts::PI * (d / 2.0).powi(2));
    let mut speed = f64::NAN;
    let mut known_e_units = true;
    let mut pending_retractions = Vec::new();
    let mut cur: Option<usize> = None;
    let mut axes = [0, 1, 2];
    let mut absolute_center = false;
    let mut motion = None;
    let mut arc_warned = false;
    for raw in text.lines() {
        let (code, comment) = match raw.split_once(';') {
            Some((c, m)) => (c.trim(), Some(m.trim())),
            None => (raw.trim(), None),
        };
        if code.is_empty() {
            if let Some(m) = comment {
                // "; estimated printing time (normal mode) = 1h 2m" / ";TIME:1234"
                let kv = m.split_once(" = ").or_else(|| m.split_once(':').filter(|(k, _)| !k.contains(' ') && k.chars().all(|c| c.is_ascii_uppercase() || c == '_')));
                if let Some((k, v)) = kv {
                    if tp.metadata.len() < 200 && !k.is_empty() && k.len() < 64 {
                        tp.metadata.entry(k.trim().to_string()).or_insert_with(|| v.trim().to_string());
                    }
                }
            }
            continue;
        }
        let words = words(code);
        let mut block = None;
        let mut unsupported = false;
        for &(letter, value) in &words {
            match (letter, value) {
                ('G', 10.0) => block = Some(10),
                ('G', 0.0 | 1.0 | 2.0 | 3.0 | 28.0 | 92.0) => block = Some(value as u8),
                ('G', 80.0) => motion = None,
                ('G', 17.0) => axes = [0, 1, 2],
                ('G', 18.0) => axes = [2, 0, 1],
                ('G', 19.0) => axes = [1, 2, 0],
                ('G', 90.1) => absolute_center = true,
                ('G', 91.1) => absolute_center = false,
                ('G', 90.0) => (abs_xyz, abs_e) = (true, true),
                ('G', 91.0) => (abs_xyz, abs_e) = (false, false),
                ('M', 82.0) => abs_e = true,
                ('M', 83.0) => abs_e = false,
                ('G', 20.0) => inch = true,
                ('G', 21.0) => inch = false,
                ('M' | 'G' | 'T', _) => unsupported = true,
                _ => {}
            }
        }
        // M200 can change E from filament length to volume.
        if words.contains(&('M', 200.0)) { known_e_units = false; }
        if unsupported { continue; }
        let get = |l: char| words.iter().find(|(c, v)| *c == l && v.is_finite()).map(|(_, v)| *v);
        let scale = if inch { 25.4 } else { 1.0 };
        if words.iter().any(|(c, _)| *c == 'F') {
            feed = get('F').unwrap_or(f64::NAN) * scale;
            speed = if feed > 0.0 { feed / 60.0 } else { f64::NAN };
        }
        match block.or(motion) {
            Some(cmd @ 0..=3) => {
                motion = Some(cmd);
                let nx = get('X').map(|v| v * scale).map_or(x, |v| if abs_xyz { v } else { x + v });
                let ny = get('Y').map(|v| v * scale).map_or(y, |v| if abs_xyz { v } else { y + v });
                let nz = get('Z').map(|v| v * scale).map_or(z, |v| if abs_xyz { v } else { z + v });
                let ne = get('E').map(|v| v * scale).map_or(e, |v| if abs_e { v } else { e + v });
                let de = ne - e;
                let start = [x,y,z];
                let end = [nx,ny,nz];
                if de < -1e-6 { mark_retraction(&mut tp.layers, cur, &mut pending_retractions, start); }
                let curved = cmd >= 2;
                let arc = if curved && words.iter().any(|(c,_)| "XYZIJKR".contains(*c)) {
                    let offsets = ['I','J','K'].map(|c| get(c).map(|v| v * scale));
                    let result = arc::Arc::new(start, end, axes, cmd == 2,
                        offsets, get('R').map(|v| v * scale), absolute_center)
                        .filter(|_| get('P').unwrap_or(1.0) == 1.0);
                    if result.is_none() && !arc_warned {
                        tp.warnings.push("Invalid or unsupported arcs are approximated by endpoint chords".into());
                        arc_warned = true;
                    }
                    result
                } else { None };
                let dist = arc.as_ref().map_or_else(|| (nx-x).hypot(ny-y).hypot(nz-z), |a| a.length(start,end));
                if dist > 0.0 && feed > 0.0 {
                    tp.estimated_s += dist / (feed / 60.0);
                }
                let extruding = de > 1e-6;
                if arc.is_some() || nx != x || ny != y || (curved && nz != z) {
                    // A new layer starts at the first extrusion at a new Z.
                    let need_layer = match cur {
                        None => true,
                        Some(i) => extruding && (tp.layers[i].z as f64 - nz).abs() > 1e-4 && tp.layers[i].extrude_mm > 0.0,
                    };
                    if need_layer {
                        tp.layers.push(Layer { retractions: std::mem::take(&mut pending_retractions), z: nz as f32, ..Default::default() });
                        cur = Some(tp.layers.len() - 1);
                    }
                    let l = &mut tp.layers[cur.expect("set")];
                    if extruding && l.extrude_mm == 0.0 {
                        l.z = nz as f32;
                    }
                    let buffer = if extruding {
                        l.extrude_mm += dist;
                        &mut l.extrude
                    } else { &mut l.travel };
                    let flow = if known_e_units && dist > 0.0 {
                        de * area.unwrap_or(f64::NAN) * speed / dist
                    } else { f64::NAN };
                    let mut previous = start.map(|v| v as f32);
                    let mut emit = |point: [f64; 3]| {
                        let point = point.map(|v| v as f32);
                        buffer.extend_from_slice(&previous);
                        buffer.extend_from_slice(&point);
                        if extruding {
                            l.speed.push(speed as f32);
                            l.flow.push(flow as f32);
                            for axis in 0..3 {
                                tp.min[axis] = tp.min[axis].min(previous[axis]).min(point[axis]);
                                tp.max[axis] = tp.max[axis].max(previous[axis]).max(point[axis]);
                            }
                        }
                        previous = point;
                    };
                    if let Some(a) = arc { a.vertices(start, end, emit); } else { emit(end); }
                    tp.moves += 1;
                }
                if de > 0.0 {
                    tp.filament_mm += de;
                }
                (x, y, z, e) = (nx, ny, nz, ne);
            }
            // Parameterized G10 also has coordinate/tool-offset dialects.
            Some(10) if words.iter().all(|(c, _)| matches!(c, 'N' | 'G')) => {
                mark_retraction(&mut tp.layers, cur, &mut pending_retractions, [x, y, z]);
            }
            Some(92) => {
                if let Some(v) = get('E') {
                    e = v * scale;
                }
                if let Some(v) = get('X') {
                    x = v * scale;
                }
                if let Some(v) = get('Y') {
                    y = v * scale;
                }
                if let Some(v) = get('Z') {
                    z = v * scale;
                }
            }
            Some(28) if !words.iter().any(|(c,_)| matches!(c, 'X' | 'Y' | 'Z')) => (x, y, z) = (0.0, 0.0, 0.0),
            _ => {}
        }
    }
    tp.layers.retain(|l| l.extrude_mm > 0.0 || !l.travel.is_empty());
    // Drop travel-only layers between extrusion layers by merging them forward.
    tp.layers.retain(|l| l.extrude_mm > 0.0);
    if tp.min[0].is_infinite() {
        tp.min = [0.0; 3];
        tp.max = [0.0; 3];
    }
    tp
}

/// Problems with the extruded volume against the bed.
pub fn check_bounds(tp: &Toolpath, bed: &Bed) -> Vec<String> {
    let mut out = Vec::new();
    if tp.layers.is_empty() {
        return out;
    }
    let (lo_x, hi_x, lo_y, hi_y) = if bed.origin_center {
        (-bed.x / 2.0, bed.x / 2.0, -bed.y / 2.0, bed.y / 2.0)
    } else {
        (0.0, bed.x, 0.0, bed.y)
    };
    let tol = 0.01;
    if tp.min[0] < lo_x - tol || tp.max[0] > hi_x + tol {
        out.push(format!("X range {:.1}..{:.1} mm leaves the bed ({lo_x:.0}..{hi_x:.0})", tp.min[0], tp.max[0]));
    }
    if tp.min[1] < lo_y - tol || tp.max[1] > hi_y + tol {
        out.push(format!("Y range {:.1}..{:.1} mm leaves the bed ({lo_y:.0}..{hi_y:.0})", tp.min[1], tp.max[1]));
    }
    if tp.min[2] < -tol {
        out.push(format!("minimum Z {:.1} mm is below the bed", tp.min[2]));
    }
    if tp.max[2] > bed.z + tol {
        out.push(format!("height {:.1} mm exceeds the build height {:.0} mm", tp.max[2], bed.z));
    }
    out
}

/// Same check for a mesh about to be printed, assuming it sits on the bed
/// at its own coordinates.
pub fn check_mesh(min: [f32; 3], max: [f32; 3], bed: &Bed) -> Vec<String> {
    let tp = Toolpath { layers: vec![Layer { extrude_mm: 1.0, ..Default::default() }], min, max, ..Default::default() };
    let mut out = check_bounds(&tp, bed);
    let size = [max[0] - min[0], max[1] - min[1], max[2] - min[2]];
    if size[0] > bed.x || size[1] > bed.y {
        out.push(format!("footprint {:.1} x {:.1} mm is larger than the bed {:.0} x {:.0} mm", size[0], size[1], bed.x, bed.y));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: &str = "; generated by PrusaSlicer 2.8\n;TIME:600\n; filament used [mm] = 123.4\nG21\nG90\nM82\nG28\nG92 E0\nG1 Z0.2 F600\nG0 X10 Y10 F6000\nG1 X20 Y10 E1 F1200\nG1 X20 Y20 E2\nG1 Z0.4\nG0 X10 Y20\nM83\nG1 X10 Y10 E0.5\nG91\nG1 X5 E0.25\nG90\nM83\nG2 X0 Y0 I1 J1 E0.1\n";

    #[test]
    fn layers_extrusion_and_metadata() {
        let t = parse(G);
        assert_eq!(t.layers.len(), 2, "{:?}", t.layers.iter().map(|l| l.z).collect::<Vec<_>>());
        assert_eq!(t.layers[0].z, 0.2);
        assert_eq!(t.layers[0].extrude.len(), 12);
        assert!((t.layers[0].extrude_mm - 20.0).abs() < 1e-9);
        assert_eq!(t.layers[1].z, 0.4);
        assert!((t.filament_mm - (2.0 + 0.5 + 0.25 + 0.1)).abs() < 1e-9, "{}", t.filament_mm);
        assert_eq!(t.metadata.get("TIME").map(String::as_str), Some("600"));
        assert_eq!(t.metadata.get("filament used [mm]").map(String::as_str), Some("123.4"));
        assert!(t.warnings.iter().any(|w| w.contains("arcs")));
        assert_eq!(t.min[0], 0.0);
        assert_eq!(t.max[0], 20.0);
        assert!(t.estimated_s > 0.0);
    }

    #[test]
    fn relative_moves_and_inches() {
        let t = parse("G20\nG91\nG1 X1 E0.1 F60\nG1 X1 E0.1\n");
        assert!((t.layers[0].extrude_mm - 50.8).abs() < 1e-6);
        assert_eq!(t.max[0], 50.8);
    }

    #[test]
    fn bounds() {
        let t = parse("G1 Z0.2\nG1 X0 Y0\nG1 X230 Y10 E5\n");
        let issues = check_bounds(&t, &Bed::default());
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert!(issues[0].starts_with("X range"));
        let delta = Bed { x: 200.0, y: 200.0, z: 300.0, origin_center: true };
        let t = parse("G1 Z0.2\nG1 X-90 Y0\nG1 X90 Y0 E5\n");
        assert!(check_bounds(&t, &delta).is_empty());
        assert!(!check_bounds(&t, &Bed::default()).is_empty(), "negative X off a corner-origin bed");
        assert_eq!(check_mesh([0.0; 3], [100.0, 100.0, 300.0], &Bed::default()).len(), 1);
    }
}
