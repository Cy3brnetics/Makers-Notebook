//! Thermal frames (Phase 10, §3.26.1). A frame is `w × h` temperatures in °C,
//! row-major. Sensors that stream one frame per text line (an MLX90640 on a
//! microcontroller printing 768 comma-separated values, or Lepton-sized
//! arrays) are parsed here; sizes are inferred from the value count.

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Frame {
    pub w: usize,
    pub h: usize,
    pub t: Vec<f32>,
}

/// Known sensor sizes by pixel count.
pub fn dims_for(n: usize) -> Option<(usize, usize)> {
    match n {
        768 => Some((32, 24)),    // MLX90640
        192 => Some((16, 12)),    // MLX90641
        64 => Some((8, 8)),       // AMG8833
        4800 => Some((80, 60)),   // Lepton 2.x
        19200 => Some((160, 120)), // Lepton 3.x
        49152 => Some((256, 192)), // InfiRay P2 / T2-class
        _ => None,
    }
}

/// One text line of numbers → a frame (size given, or inferred).
pub fn parse_line(line: &str, dims: Option<(usize, usize)>) -> Option<Frame> {
    let t: Vec<f32> = line.split([',', ' ', '\t', ';']).filter(|s| !s.is_empty()).map(|s| s.trim().parse::<f32>()).collect::<Result<_, _>>().ok()?;
    let (w, h) = dims.filter(|(w, h)| w * h == t.len()).or_else(|| dims_for(t.len()))?;
    if t.iter().any(|v| !v.is_finite() || *v < -60.0 || *v > 1200.0) {
        return None;
    }
    Some(Frame { w, h, t })
}

/// A CSV file of rows → one frame.
pub fn parse_csv(text: &str) -> Option<Frame> {
    let rows: Vec<Vec<f32>> = text.lines().filter(|l| !l.trim().is_empty()).filter_map(|l| l.split(',').map(|s| s.trim().parse::<f32>().ok()).collect::<Option<Vec<_>>>()).collect();
    let w = rows.first()?.len();
    if w == 0 || rows.iter().any(|r| r.len() != w) {
        return None;
    }
    Some(Frame { w, h: rows.len(), t: rows.concat() })
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Stats {
    pub min: f32,
    pub max: f32,
    pub mean: f32,
    pub min_at: (usize, usize),
    pub max_at: (usize, usize),
}

/// Statistics over a rectangle (x0..x1, y0..y1 exclusive), or the whole frame.
pub fn stats(f: &Frame, rect: Option<(usize, usize, usize, usize)>) -> Option<Stats> {
    let (x0, y0, x1, y1) = rect.map(|(a, b, c, d)| (a.min(f.w), b.min(f.h), c.min(f.w), d.min(f.h))).unwrap_or((0, 0, f.w, f.h));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let mut s = Stats { min: f32::MAX, max: f32::MIN, mean: 0.0, min_at: (x0, y0), max_at: (x0, y0) };
    let mut sum = 0.0f64;
    for y in y0..y1 {
        for x in x0..x1 {
            let v = f.t[y * f.w + x];
            sum += v as f64;
            if v < s.min {
                s.min = v;
                s.min_at = (x, y);
            }
            if v > s.max {
                s.max = v;
                s.max_at = (x, y);
            }
        }
    }
    s.mean = (sum / ((x1 - x0) * (y1 - y0)) as f64) as f32;
    Some(s)
}

/// A synthetic MLX90640-sized frame: a 24 °C board with a regulator hot spot that drifts and warms.
pub fn demo(step: u32) -> Frame {
    let (w, h) = (32, 24);
    let a = step as f32 * 0.15;
    let (cx, cy) = (16.0 + 7.0 * a.cos(), 12.0 + 5.0 * a.sin());
    let peak = 45.0 + 25.0 * ((step % 200) as f32 / 200.0);
    let t = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| {
        let d2 = (x as f32 - cx).powi(2) + (y as f32 - cy).powi(2);
        24.0 + (peak - 24.0) * (-d2 / 8.0).exp() + 3.0 * (-((x as f32 - 4.0).powi(2) + (y as f32 - 18.0).powi(2)) / 20.0).exp()
    }).collect();
    Frame { w, h, t }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_stats() {
        let line = (0..768).map(|i| if i == 100 { "61.5".to_string() } else { format!("{:.1}", 24.0 + (i % 7) as f32 * 0.1) }).collect::<Vec<_>>().join(",");
        let f = parse_line(&line, None).unwrap();
        assert_eq!((f.w, f.h), (32, 24));
        let s = stats(&f, None).unwrap();
        assert_eq!((s.max, s.max_at), (61.5, (100 % 32, 100 / 32)));
        assert!((s.min - 24.0).abs() < 1e-6);
        let roi = stats(&f, Some((0, 0, 2, 2))).unwrap();
        assert!(roi.max < 30.0);
        assert!(parse_line("1,2,3", None).is_none());
        assert_eq!(parse_line("1 2 3 4 5 6", Some((3, 2))).unwrap().w, 3);
        assert!(parse_line(&vec!["9999"; 64].join(","), None).is_none(), "out of range");
        let c = parse_csv("20,21\n22,23\n24,25\n").unwrap();
        assert_eq!((c.w, c.h, c.t[5]), (2, 3, 25.0));
        let d = demo(10);
        assert!(stats(&d, None).unwrap().max > 44.0);
    }
}
