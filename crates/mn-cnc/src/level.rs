//! Height-map auto-levelling: a probe grid, bilinear interpolation, and a
//! G-code rewrite that splits long moves and adds the surface offset to Z.

use crate::num;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Grid {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
    pub nx: usize,
    pub ny: usize,
    /// Probed Z, row-major (ny rows of nx), relative to the first point.
    #[serde(default)]
    pub z: Vec<f64>,
}

impl Grid {
    pub fn points(&self) -> Vec<(f64, f64)> {
        let mut out = Vec::new();
        for j in 0..self.ny {
            // Serpentine order keeps probe travel short.
            let row: Vec<usize> = if j % 2 == 0 { (0..self.nx).collect() } else { (0..self.nx).rev().collect() };
            for i in row {
                out.push(self.at(i, j));
            }
        }
        out
    }
    fn at(&self, i: usize, j: usize) -> (f64, f64) {
        let fx = if self.nx > 1 { i as f64 / (self.nx - 1) as f64 } else { 0.0 };
        let fy = if self.ny > 1 { j as f64 / (self.ny - 1) as f64 } else { 0.0 };
        (self.x0 + (self.x1 - self.x0) * fx, self.y0 + (self.y1 - self.y0) * fy)
    }
    /// Store probe results given in `points()` order.
    pub fn set_probed(&mut self, probed: &[f64]) -> Result<(), String> {
        if probed.len() != self.nx * self.ny {
            return Err(format!("expected {} probe points, got {}", self.nx * self.ny, probed.len()));
        }
        let mut z = vec![0.0; self.nx * self.ny];
        let mut k = 0;
        for j in 0..self.ny {
            let row: Vec<usize> = if j % 2 == 0 { (0..self.nx).collect() } else { (0..self.nx).rev().collect() };
            for i in row {
                z[j * self.nx + i] = probed[k];
                k += 1;
            }
        }
        let z0 = z[0];
        self.z = z.into_iter().map(|v| v - z0).collect();
        Ok(())
    }
    /// Surface offset at (x, y), clamped to the grid.
    pub fn offset(&self, x: f64, y: f64) -> f64 {
        if self.z.len() != self.nx * self.ny || self.z.is_empty() {
            return 0.0;
        }
        let fx = if self.nx > 1 { ((x - self.x0) / (self.x1 - self.x0) * (self.nx - 1) as f64).clamp(0.0, (self.nx - 1) as f64) } else { 0.0 };
        let fy = if self.ny > 1 { ((y - self.y0) / (self.y1 - self.y0) * (self.ny - 1) as f64).clamp(0.0, (self.ny - 1) as f64) } else { 0.0 };
        let (i, j) = ((fx.floor() as usize).min(self.nx.saturating_sub(2)), (fy.floor() as usize).min(self.ny.saturating_sub(2)));
        let (tx, ty) = (fx - i as f64, fy - j as f64);
        let z = |i: usize, j: usize| self.z[j.min(self.ny - 1) * self.nx + i.min(self.nx - 1)];
        let a = z(i, j) * (1.0 - tx) + z(i + 1, j) * tx;
        let b = z(i, j + 1) * (1.0 - tx) + z(i + 1, j + 1) * tx;
        a * (1.0 - ty) + b * ty
    }
}

/// Probe program for GRBL: for each grid point, rapid to it at `safe` Z,
/// G38.2 down to `depth` at `feed`, record `[PRB:…]`, retract.
pub fn probe_program(g: &Grid, safe: f64, depth: f64, feed: f64) -> Vec<String> {
    let mut out = vec!["G21 G90".to_string(), format!("G0 Z{}", num(safe))];
    for (x, y) in g.points() {
        out.push(format!("G0 X{} Y{}", num(x), num(y)));
        out.push(format!("G38.2 Z{} F{}", num(depth), num(feed)));
        out.push(format!("G0 Z{}", num(safe)));
    }
    out
}

/// Rewrite absolute (G90, mm) G-code so every cutting move follows the
/// surface: moves longer than `seg` are split, Z gets the grid offset.
pub fn apply(program: &str, g: &Grid, seg: f64) -> Result<String, String> {
    let (mut x, mut y, mut z) = (0.0f64, 0.0f64, 0.0f64);
    let mut motion = 0u32;
    let mut out = Vec::new();
    for raw in program.lines() {
        let line = raw.split(';').next().unwrap_or("").trim().to_ascii_uppercase();
        if line.contains("G91") {
            return Err("relative mode (G91) is not supported by auto-levelling".into());
        }
        if line.contains("G20") {
            return Err("inch programs (G20) are not supported by auto-levelling".into());
        }
        if line.contains("G2 ") || line.contains("G3 ") || line.contains("G02") || line.contains("G03") {
            return Err("arcs (G2/G3) are not supported by auto-levelling yet; export lines".into());
        }
        let word = |c: char| -> Option<f64> {
            let i = line.find(c)?;
            let rest = &line[i + 1..];
            let end = rest.find(|ch: char| !(ch.is_ascii_digit() || ch == '.' || ch == '-' || ch == '+')).unwrap_or(rest.len());
            rest[..end].parse().ok()
        };
        for (i, _) in line.match_indices('G') {
            let rest = &line[i + 1..];
            let end = rest.find(|ch: char| !ch.is_ascii_digit()).unwrap_or(rest.len());
            if let Ok(n) = rest[..end].parse::<u32>() {
                if n <= 1 {
                    motion = n;
                }
            }
        }
        let (nx, ny, nz) = (word('X'), word('Y'), word('Z'));
        if nx.is_none() && ny.is_none() && nz.is_none() {
            out.push(raw.to_string());
            continue;
        }
        let (tx, ty, tz) = (nx.unwrap_or(x), ny.unwrap_or(y), nz.unwrap_or(z));
        // Keep F/S and other words on the first segment.
        let extra: String = line.split_whitespace().filter(|w| !w.starts_with(['X', 'Y', 'Z', 'G'])).collect::<Vec<_>>().join(" ");
        let len = (tx - x).hypot(ty - y);
        let n = if motion == 1 && len > seg { (len / seg).ceil() as usize } else { 1 };
        for k in 1..=n {
            let t = k as f64 / n as f64;
            let (px, py, pz) = (x + (tx - x) * t, y + (ty - y) * t, z + (tz - z) * t);
            let mut l = format!("G{motion} X{} Y{} Z{}", num(px), num(py), num(pz + g.offset(px, py)));
            if k == 1 && !extra.is_empty() {
                l.push(' ');
                l.push_str(&extra);
            }
            out.push(l);
        }
        (x, y, z) = (tx, ty, tz);
    }
    Ok(out.join("\n") + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_interpolation_and_rewrite() {
        let mut g = Grid { x0: 0.0, y0: 0.0, x1: 100.0, y1: 50.0, nx: 3, ny: 2, z: vec![] };
        let pts = g.points();
        assert_eq!(pts, [(0.0, 0.0), (50.0, 0.0), (100.0, 0.0), (100.0, 50.0), (50.0, 50.0), (0.0, 50.0)]);
        // A plane tilting 0.1 mm per 100 mm in X: z = x/1000 (probed in serpentine order).
        let probed: Vec<f64> = pts.iter().map(|p| p.0 / 1000.0 - 1.5).collect();
        g.set_probed(&probed).unwrap();
        assert!((g.offset(50.0, 25.0) - 0.05).abs() < 1e-9);
        assert!((g.offset(200.0, 25.0) - 0.1).abs() < 1e-9, "clamped");
        let prog = "G21 G90\nG0 Z1\nG0 X0 Y10\nG1 Z-0.1 F100\nG1 X100 Y10 F300 ; cut\nM5\n";
        let out = apply(prog, &g, 10.0).unwrap();
        let cuts: Vec<&str> = out.lines().filter(|l| l.starts_with("G1 X")).collect();
        assert_eq!(cuts.len(), 11); // plunge + 10 segments
        assert!(out.contains("G1 X100 Y10 Z0"), "{out}"); // −0.1 + 0.1 at x=100
        assert!(out.contains("G1 X10 Y10 Z-0.09 F300"), "{out}");
        assert!(apply("G91\nG1 X1", &g, 1.0).is_err());
        let p = probe_program(&g, 2.0, -5.0, 50.0);
        assert_eq!(p.iter().filter(|l| l.starts_with("G38.2")).count(), 6);
    }
}
