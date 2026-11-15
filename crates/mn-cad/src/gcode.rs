//! G-code toolpaths for the layer inspector, slicer header metadata, and a
//! print-volume check. Time is a rough feed-rate estimate (no acceleration);
//! slicer header values are reported separately when present.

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

fn word(tok: &str) -> Option<(char, f64)> {
    let mut c = tok.chars();
    let l = c.next()?.to_ascii_uppercase();
    c.as_str().parse().ok().map(|v| (l, v))
}

pub fn parse(text: &str) -> Toolpath {
    let mut tp = Toolpath { min: [f32::INFINITY; 3], max: [f32::NEG_INFINITY; 3], ..Default::default() };
    let (mut x, mut y, mut z, mut e) = (0f64, 0f64, 0f64, 0f64);
    let mut feed = 1500.0f64; // mm/min
    let (mut abs_xyz, mut abs_e, mut inch) = (true, true, false);
    let mut cur: Option<usize> = None;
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
        let mut it = code.split_whitespace();
        let Some(cmd) = it.next().map(|c| c.to_ascii_uppercase()) else { continue };
        let words: Vec<(char, f64)> = it.filter_map(word).collect();
        let get = |l: char| words.iter().find(|(c, _)| *c == l).map(|(_, v)| *v);
        let scale = if inch { 25.4 } else { 1.0 };
        match cmd.as_str() {
            "G0" | "G00" | "G1" | "G01" | "G2" | "G02" | "G3" | "G03" => {
                if (cmd.starts_with("G2") || cmd.starts_with("G3") || cmd == "G02" || cmd == "G03") && !arc_warned {
                    tp.warnings.push("arcs (G2/G3) are drawn as straight chords".into());
                    arc_warned = true;
                }
                if let Some(f) = get('F') {
                    feed = f * scale;
                }
                let nx = get('X').map(|v| v * scale).map_or(x, |v| if abs_xyz { v } else { x + v });
                let ny = get('Y').map(|v| v * scale).map_or(y, |v| if abs_xyz { v } else { y + v });
                let nz = get('Z').map(|v| v * scale).map_or(z, |v| if abs_xyz { v } else { z + v });
                let ne = get('E').map(|v| v * scale).map_or(e, |v| if abs_e { v } else { e + v });
                let de = ne - e;
                let dist = ((nx - x).powi(2) + (ny - y).powi(2) + (nz - z).powi(2)).sqrt();
                if dist > 0.0 && feed > 0.0 {
                    tp.estimated_s += dist / (feed / 60.0);
                }
                let extruding = de > 1e-6 && (nx != x || ny != y);
                if extruding || (nx != x || ny != y) {
                    // A new layer starts at the first extrusion at a new Z.
                    let need_layer = match cur {
                        None => true,
                        Some(i) => extruding && (tp.layers[i].z as f64 - nz).abs() > 1e-4 && tp.layers[i].extrude_mm > 0.0,
                    };
                    if need_layer {
                        tp.layers.push(Layer { z: nz as f32, ..Default::default() });
                        cur = Some(tp.layers.len() - 1);
                    }
                    let l = &mut tp.layers[cur.expect("set")];
                    if extruding && l.extrude_mm == 0.0 {
                        l.z = nz as f32;
                    }
                    let seg = [x as f32, y as f32, z as f32, nx as f32, ny as f32, nz as f32];
                    if extruding {
                        l.extrude.extend_from_slice(&seg);
                        l.extrude_mm += dist;
                        for (k, v) in [nx, ny, nz, x, y, z].iter().enumerate() {
                            let a = k % 3;
                            tp.min[a] = tp.min[a].min(*v as f32);
                            tp.max[a] = tp.max[a].max(*v as f32);
                        }
                    } else {
                        l.travel.extend_from_slice(&seg);
                    }
                    tp.moves += 1;
                }
                if de > 0.0 {
                    tp.filament_mm += de;
                }
                (x, y, z, e) = (nx, ny, nz, ne);
            }
            // As in Marlin/Klipper: G90/G91 switch E too; M82/M83 then
            // override E alone.
            "G90" => (abs_xyz, abs_e) = (true, true),
            "G91" => (abs_xyz, abs_e) = (false, false),
            "M82" => abs_e = true,
            "M83" => abs_e = false,
            "G20" => inch = true,
            "G21" => inch = false,
            "G92" => {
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
            "G28" if words.is_empty() => (x, y, z) = (0.0, 0.0, 0.0),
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
