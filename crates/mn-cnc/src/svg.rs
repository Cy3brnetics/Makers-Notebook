//! SVG → laser G-code: paths, shapes and group transforms flattened to
//! polylines in millimetres (origin bottom-left), grouped into layers by
//! stroke colour, ordered to cut short travel, and emitted with per-layer
//! power (S), speed (F) and passes.

use crate::num;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

type P = (f64, f64);
/// Affine transform [a b c d e f]: x' = a x + c y + e, y' = b x + d y + f.
type M = [f64; 6];
const ID: M = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

fn mul(m: &M, n: &M) -> M {
    [m[0] * n[0] + m[2] * n[1], m[1] * n[0] + m[3] * n[1], m[0] * n[2] + m[2] * n[3], m[1] * n[2] + m[3] * n[3], m[0] * n[4] + m[2] * n[5] + m[4], m[1] * n[4] + m[3] * n[5] + m[5]]
}
fn apply(m: &M, p: P) -> P {
    (m[0] * p.0 + m[2] * p.1 + m[4], m[1] * p.0 + m[3] * p.1 + m[5])
}

fn nums(s: &str) -> Vec<f64> {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_digit() || c == b'-' || c == b'+' || c == b'.' {
            let st = i;
            i += 1;
            let mut dot = c == b'.';
            while i < b.len() {
                let d = b[i];
                if d.is_ascii_digit() {
                    i += 1;
                } else if d == b'.' && !dot {
                    dot = true;
                    i += 1;
                } else if (d == b'e' || d == b'E') && i + 1 < b.len() {
                    i += 1;
                    if b[i] == b'-' || b[i] == b'+' {
                        i += 1;
                    }
                } else {
                    break;
                }
            }
            if let Ok(v) = s[st..i].parse() {
                out.push(v);
            }
        } else {
            i += 1;
        }
    }
    out
}

fn parse_transform(t: &str) -> M {
    let mut m = ID;
    for part in t.split(')') {
        let Some((name, args)) = part.split_once('(') else { continue };
        let a = nums(args);
        let n = match name.trim().trim_start_matches(',').trim() {
            "matrix" if a.len() == 6 => [a[0], a[1], a[2], a[3], a[4], a[5]],
            "translate" => [1.0, 0.0, 0.0, 1.0, *a.first().unwrap_or(&0.0), *a.get(1).unwrap_or(&0.0)],
            "scale" => {
                let sx = *a.first().unwrap_or(&1.0);
                [sx, 0.0, 0.0, *a.get(1).unwrap_or(&sx), 0.0, 0.0]
            }
            "rotate" => {
                let r = a.first().unwrap_or(&0.0).to_radians();
                let rot = [r.cos(), r.sin(), -r.sin(), r.cos(), 0.0, 0.0];
                if a.len() == 3 {
                    mul(&mul(&[1.0, 0.0, 0.0, 1.0, a[1], a[2]], &rot), &[1.0, 0.0, 0.0, 1.0, -a[1], -a[2]])
                } else {
                    rot
                }
            }
            _ => ID,
        };
        m = mul(&m, &n);
    }
    m
}

fn cubic(p0: P, p1: P, p2: P, p3: P, out: &mut Vec<P>, tol: f64) {
    let len = ((p1.0 - p0.0).hypot(p1.1 - p0.1)) + ((p2.0 - p1.0).hypot(p2.1 - p1.1)) + ((p3.0 - p2.0).hypot(p3.1 - p2.1));
    let n = ((len / tol).sqrt().ceil() as usize).clamp(2, 200);
    for k in 1..=n {
        let t = k as f64 / n as f64;
        let u = 1.0 - t;
        out.push((
            u * u * u * p0.0 + 3.0 * u * u * t * p1.0 + 3.0 * u * t * t * p2.0 + t * t * t * p3.0,
            u * u * u * p0.1 + 3.0 * u * u * t * p1.1 + 3.0 * u * t * t * p2.1 + t * t * t * p3.1,
        ));
    }
}

/// SVG endpoint arc → points (implementation notes, SVG 1.1 appendix F.6).
#[allow(clippy::too_many_arguments)]
fn arc(p0: P, rx: f64, ry: f64, phi: f64, large: bool, sweep: bool, p1: P, out: &mut Vec<P>, tol: f64) {
    if p0 == p1 {
        return;
    }
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx == 0.0 || ry == 0.0 {
        out.push(p1);
        return;
    }
    let (s, c) = phi.to_radians().sin_cos();
    let (dx, dy) = ((p0.0 - p1.0) / 2.0, (p0.1 - p1.1) / 2.0);
    let (x1, y1) = (c * dx + s * dy, -s * dx + c * dy);
    let lam = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
    if lam > 1.0 {
        rx *= lam.sqrt();
        ry *= lam.sqrt();
    }
    let num_ = (rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1).max(0.0);
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut k = (num_ / den).sqrt();
    if large == sweep {
        k = -k;
    }
    let (cx1, cy1) = (k * rx * y1 / ry, -k * ry * x1 / rx);
    let (cx, cy) = (c * cx1 - s * cy1 + (p0.0 + p1.0) / 2.0, s * cx1 + c * cy1 + (p0.1 + p1.1) / 2.0);
    let ang = |ux: f64, uy: f64, vx: f64, vy: f64| (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
    let t1 = ang(1.0, 0.0, (x1 - cx1) / rx, (y1 - cy1) / ry);
    let mut dt = ang((x1 - cx1) / rx, (y1 - cy1) / ry, (-x1 - cx1) / rx, (-y1 - cy1) / ry);
    if !sweep && dt > 0.0 {
        dt -= 2.0 * std::f64::consts::PI;
    } else if sweep && dt < 0.0 {
        dt += 2.0 * std::f64::consts::PI;
    }
    let n = ((dt.abs() * rx.max(ry) / tol).sqrt().ceil() as usize).clamp(4, 360);
    for i in 1..=n {
        let t = t1 + dt * i as f64 / n as f64;
        let (x, y) = (rx * t.cos(), ry * t.sin());
        out.push((c * x - s * y + cx, s * x + c * y + cy));
    }
}

/// Path data → polylines (in SVG user units, before transforms).
pub fn path(d: &str, tol: f64) -> Vec<Vec<P>> {
    let mut out: Vec<Vec<P>> = Vec::new();
    let mut cur: Vec<P> = Vec::new();
    let (mut pos, mut start, mut last_ctrl): (P, P, Option<P>) = ((0.0, 0.0), (0.0, 0.0), None);
    // Split into command letters and their numbers.
    let mut tokens: Vec<(u8, Vec<f64>)> = Vec::new();
    let mut s = 0;
    let b = d.as_bytes();
    for i in 0..=b.len() {
        if i == b.len() || (b[i].is_ascii_alphabetic() && b[i] != b'e' && b[i] != b'E') {
            if i > s {
                let c = b[s];
                if c.is_ascii_alphabetic() {
                    tokens.push((c, nums(&d[s + 1..i])));
                }
            }
            s = i;
        }
    }
    let flush = |cur: &mut Vec<P>, out: &mut Vec<Vec<P>>| {
        if cur.len() > 1 {
            out.push(std::mem::take(cur));
        } else {
            cur.clear();
        }
    };
    for (c, args) in tokens {
        let rel = c.is_ascii_lowercase();
        let up = c.to_ascii_uppercase();
        let base = |pos: P| if rel { pos } else { (0.0, 0.0) };
        match up {
            b'Z' => {
                if !cur.is_empty() {
                    cur.push(start);
                }
                flush(&mut cur, &mut out);
                pos = start;
                last_ctrl = None;
                continue;
            }
            b'M' => {
                for (k, ch) in args.chunks(2).enumerate() {
                    if ch.len() < 2 {
                        break;
                    }
                    let o = base(pos);
                    pos = (o.0 + ch[0], o.1 + ch[1]);
                    if k == 0 {
                        flush(&mut cur, &mut out);
                        start = pos;
                    }
                    cur.push(pos);
                }
            }
            b'L' => {
                for ch in args.chunks(2).filter(|c| c.len() == 2) {
                    let o = base(pos);
                    pos = (o.0 + ch[0], o.1 + ch[1]);
                    cur.push(pos);
                }
            }
            b'H' => {
                for &x in &args {
                    pos = (if rel { pos.0 + x } else { x }, pos.1);
                    cur.push(pos);
                }
            }
            b'V' => {
                for &y in &args {
                    pos = (pos.0, if rel { pos.1 + y } else { y });
                    cur.push(pos);
                }
            }
            b'C' | b'S' => {
                let step = if up == b'C' { 6 } else { 4 };
                for ch in args.chunks(step).filter(|c| c.len() == step) {
                    let o = base(pos);
                    let (c1, c2, p) = if up == b'C' {
                        ((o.0 + ch[0], o.1 + ch[1]), (o.0 + ch[2], o.1 + ch[3]), (o.0 + ch[4], o.1 + ch[5]))
                    } else {
                        let r = last_ctrl.map(|l| (2.0 * pos.0 - l.0, 2.0 * pos.1 - l.1)).unwrap_or(pos);
                        (r, (o.0 + ch[0], o.1 + ch[1]), (o.0 + ch[2], o.1 + ch[3]))
                    };
                    if cur.is_empty() {
                        cur.push(pos);
                    }
                    cubic(pos, c1, c2, p, &mut cur, tol);
                    last_ctrl = Some(c2);
                    pos = p;
                }
                continue;
            }
            b'Q' | b'T' => {
                let step = if up == b'Q' { 4 } else { 2 };
                for ch in args.chunks(step).filter(|c| c.len() == step) {
                    let o = base(pos);
                    let (q, p) = if up == b'Q' {
                        ((o.0 + ch[0], o.1 + ch[1]), (o.0 + ch[2], o.1 + ch[3]))
                    } else {
                        (last_ctrl.map(|l| (2.0 * pos.0 - l.0, 2.0 * pos.1 - l.1)).unwrap_or(pos), (o.0 + ch[0], o.1 + ch[1]))
                    };
                    let c1 = (pos.0 + 2.0 / 3.0 * (q.0 - pos.0), pos.1 + 2.0 / 3.0 * (q.1 - pos.1));
                    let c2 = (p.0 + 2.0 / 3.0 * (q.0 - p.0), p.1 + 2.0 / 3.0 * (q.1 - p.1));
                    if cur.is_empty() {
                        cur.push(pos);
                    }
                    cubic(pos, c1, c2, p, &mut cur, tol);
                    last_ctrl = Some(q);
                    pos = p;
                }
                continue;
            }
            b'A' => {
                for ch in args.chunks(7).filter(|c| c.len() == 7) {
                    let o = base(pos);
                    let p = (o.0 + ch[5], o.1 + ch[6]);
                    if cur.is_empty() {
                        cur.push(pos);
                    }
                    arc(pos, ch[0], ch[1], ch[2], ch[3] != 0.0, ch[4] != 0.0, p, &mut cur, tol);
                    pos = p;
                }
            }
            _ => {}
        }
        last_ctrl = None;
    }
    flush(&mut cur, &mut out);
    out
}

fn unit_mm(s: &str) -> Option<(f64, bool)> {
    let v: f64 = s.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%').trim().parse().ok()?;
    let u = s.trim().trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == '-');
    let mm = match u {
        "mm" => 1.0,
        "cm" => 10.0,
        "in" => 25.4,
        "pt" => 25.4 / 72.0,
        "pc" => 25.4 / 6.0,
        "px" | "" => 25.4 / 96.0,
        _ => return None,
    };
    Some((v * mm, u != "px" && !u.is_empty()))
}

#[derive(Debug, Clone, Serialize)]
pub struct Shape {
    /// Stroke (or fill) colour, normalised like "#ff0000"; "" if none.
    pub color: String,
    pub pts: Vec<P>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Drawing {
    pub width_mm: f64,
    pub height_mm: f64,
    pub shapes: Vec<Shape>,
}

fn color_of(n: &roxmltree::Node, inherited: &str) -> String {
    let style = n.attribute("style").unwrap_or("");
    let from_style = |k: &str| style.split(';').find_map(|kv| kv.split_once(':').filter(|(a, _)| a.trim() == k).map(|(_, v)| v.trim().to_string()));
    let c = from_style("stroke").or_else(|| n.attribute("stroke").map(str::to_string)).filter(|c| c != "none").or_else(|| from_style("fill").or_else(|| n.attribute("fill").map(str::to_string)).filter(|c| c != "none"));
    match c {
        Some(c) => normalise(&c),
        None => inherited.to_string(),
    }
}

fn normalise(c: &str) -> String {
    let c = c.trim().to_ascii_lowercase();
    match c.as_str() {
        "black" => "#000000".into(),
        "red" => "#ff0000".into(),
        "blue" => "#0000ff".into(),
        "green" => "#008000".into(),
        "lime" => "#00ff00".into(),
        _ if c.len() == 4 && c.starts_with('#') => {
            let b: Vec<char> = c.chars().collect();
            format!("#{0}{0}{1}{1}{2}{2}", b[1], b[2], b[3])
        }
        _ => c,
    }
}

/// Parse an SVG into shapes in millimetres, origin at the bottom-left.
pub fn parse(text: &str, tol_mm: f64) -> Result<Drawing, String> {
    let doc = roxmltree::Document::parse(text).map_err(|e| e.to_string())?;
    let root = doc.root_element();
    if root.tag_name().name() != "svg" {
        return Err("not an SVG".into());
    }
    let vb: Vec<f64> = root.attribute("viewBox").map(nums).unwrap_or_default();
    let (w, h) = (root.attribute("width").and_then(unit_mm), root.attribute("height").and_then(unit_mm));
    let (vw, vh) = if vb.len() == 4 { (vb[2], vb[3]) } else { (w.map(|x| x.0 / (25.4 / 96.0)).unwrap_or(100.0), h.map(|x| x.0 / (25.4 / 96.0)).unwrap_or(100.0)) };
    let (wmm, hmm) = (w.map(|x| x.0).unwrap_or(vw * 25.4 / 96.0), h.map(|x| x.0).unwrap_or(vh * 25.4 / 96.0));
    let (ox, oy) = if vb.len() == 4 { (vb[0], vb[1]) } else { (0.0, 0.0) };
    let (sx, sy) = (wmm / vw, hmm / vh);
    // user units → mm with y flipped.
    let base: M = [sx, 0.0, 0.0, -sy, -ox * sx, hmm + oy * sy];
    let tol_units = tol_mm / sx.max(1e-9);
    let mut shapes = Vec::new();
    fn walk(n: roxmltree::Node, m: M, col: &str, tol: f64, out: &mut Vec<Shape>) {
        let m = match n.attribute("transform") {
            Some(t) => mul(&m, &parse_transform(t)),
            None => m,
        };
        let col = color_of(&n, col);
        let a = |k: &str| n.attribute(k).and_then(|v| v.trim_end_matches("px").parse::<f64>().ok()).unwrap_or(0.0);
        let polys: Vec<Vec<P>> = match n.tag_name().name() {
            "path" => path(n.attribute("d").unwrap_or(""), tol),
            "rect" => {
                let (x, y, w, h) = (a("x"), a("y"), a("width"), a("height"));
                vec![vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h), (x, y)]]
            }
            "circle" | "ellipse" => {
                let (cx, cy) = (a("cx"), a("cy"));
                let (rx, ry) = if n.tag_name().name() == "circle" { (a("r"), a("r")) } else { (a("rx"), a("ry")) };
                let k = ((2.0 * std::f64::consts::PI * rx.max(ry) / tol).sqrt().ceil() as usize).clamp(12, 360);
                vec![(0..=k).map(|i| { let t = 2.0 * std::f64::consts::PI * i as f64 / k as f64; (cx + rx * t.cos(), cy + ry * t.sin()) }).collect()]
            }
            "line" => vec![vec![(a("x1"), a("y1")), (a("x2"), a("y2"))]],
            "polyline" | "polygon" => {
                let v = nums(n.attribute("points").unwrap_or(""));
                let mut pts: Vec<P> = v.chunks(2).filter(|c| c.len() == 2).map(|c| (c[0], c[1])).collect();
                if n.tag_name().name() == "polygon" && !pts.is_empty() {
                    pts.push(pts[0]);
                }
                vec![pts]
            }
            "defs" | "clipPath" | "mask" | "symbol" | "metadata" | "title" => return,
            _ => vec![],
        };
        for p in polys.into_iter().filter(|p| p.len() > 1) {
            out.push(Shape { color: col.clone(), pts: p.into_iter().map(|q| apply(&m, q)).collect() });
        }
        for c in n.children().filter(|c| c.is_element()) {
            walk(c, m, &col, tol, out);
        }
    }
    for c in root.children().filter(|c| c.is_element()) {
        walk(c, base, "#000000", tol_units, &mut shapes);
    }
    Ok(Drawing { width_mm: wmm, height_mm: hmm, shapes })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    /// Laser power as S value (0–`s_max`).
    pub power: f64,
    /// mm/min
    pub speed: f64,
    pub passes: u32,
    #[serde(default = "yes")]
    pub enabled: bool,
}
fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Serialize)]
pub struct Job {
    pub gcode: String,
    pub cut_mm: f64,
    pub travel_mm: f64,
    pub est_seconds: f64,
}

fn dist(a: P, b: P) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// Laser G-code (GRBL laser mode: M4 dynamic power). Shapes of each enabled
/// colour are cut `passes` times, nearest-next ordering within a layer.
pub fn laser_gcode(d: &Drawing, layers: &BTreeMap<String, Layer>, s_max: f64, travel_speed: f64) -> Job {
    let mut g = vec!["; Maker's Notebook laser job".to_string(), "G21 G90".into(), "M4 S0".into()];
    let (mut cut, mut travel, mut secs) = (0.0, 0.0, 0.0);
    let mut at: P = (0.0, 0.0);
    for (color, l) in layers.iter().filter(|(_, l)| l.enabled && l.passes > 0 && l.speed > 0.0) {
        let mut todo: Vec<&Shape> = d.shapes.iter().filter(|s| &s.color == color).collect();
        if todo.is_empty() {
            continue;
        }
        g.push(format!("; layer {color}: S{} F{} ×{}", num(l.power.min(s_max)), num(l.speed), l.passes));
        // Order by nearest start (reversing open paths when their end is closer).
        let mut ordered: Vec<Vec<P>> = Vec::new();
        let mut here = at;
        while !todo.is_empty() {
            let (k, rev, _) = todo.iter().enumerate().map(|(k, s)| {
                let (a, b) = (dist(here, s.pts[0]), dist(here, *s.pts.last().unwrap()));
                if b < a { (k, true, b) } else { (k, false, a) }
            }).min_by(|x, y| x.2.total_cmp(&y.2)).unwrap();
            let s = todo.swap_remove(k);
            let mut p = s.pts.clone();
            if rev {
                p.reverse();
            }
            here = *p.last().unwrap();
            ordered.push(p);
        }
        for pass in 0..l.passes {
            if l.passes > 1 {
                g.push(format!("; pass {}", pass + 1));
            }
            for p in &ordered {
                travel += dist(at, p[0]);
                secs += dist(at, p[0]) / travel_speed * 60.0;
                g.push(format!("G0 X{} Y{} S0", num(p[0].0), num(p[0].1)));
                let mut first = true;
                for w in p.windows(2) {
                    let len = dist(w[0], w[1]);
                    cut += len;
                    secs += len / l.speed * 60.0;
                    if first {
                        g.push(format!("G1 X{} Y{} S{} F{}", num(w[1].0), num(w[1].1), num(l.power.min(s_max)), num(l.speed)));
                        first = false;
                    } else {
                        g.push(format!("G1 X{} Y{}", num(w[1].0), num(w[1].1)));
                    }
                }
                at = *p.last().unwrap();
            }
        }
    }
    g.push("M5 S0".into());
    g.push("G0 X0 Y0".into());
    Job { gcode: g.join("\n") + "\n", cut_mm: cut, travel_mm: travel, est_seconds: secs }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_commands() {
        let p = path("M10 10 h 20 v 20 H 10 Z", 0.1);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0], [(10.0, 10.0), (30.0, 10.0), (30.0, 30.0), (10.0, 30.0), (10.0, 10.0)]);
        let c = path("M0,0 C 0,10 10,10 10,0", 0.05);
        let top = c[0].iter().map(|p| p.1).fold(0.0, f64::max);
        assert!((top - 7.5).abs() < 0.05, "{top}"); // cubic midpoint height = 0.75·10
        let a = path("M0 0 A 5 5 0 0 1 10 0", 0.01);
        let max_y = a[0].iter().map(|p| p.1.abs()).fold(0.0, f64::max);
        assert!((max_y - 5.0).abs() < 0.01, "{max_y}");
        assert_eq!(path("M0 0 L1 1 M5 5 l1 0", 0.1).len(), 2);
        assert_eq!(nums("1e-1,2-3.5.5"), [0.1, 2.0, -3.5, 0.5]);
    }

    #[test]
    fn svg_to_mm_with_flip_transform_and_layers() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="50mm" viewBox="0 0 200 100">
          <rect x="0" y="0" width="20" height="10" stroke="red" fill="none"/>
          <g transform="translate(100,50)"><circle r="10" style="stroke:#00F;fill:none"/></g>
          <defs><path d="M0 0 L5 5"/></defs>
        </svg>"##;
        let d = parse(svg, 0.05).unwrap();
        assert_eq!((d.width_mm, d.height_mm), (100.0, 50.0));
        assert_eq!(d.shapes.len(), 2);
        let r = &d.shapes[0];
        assert_eq!(r.color, "#ff0000");
        // (0,0) user units → (0, 50 mm) after the flip; (20,10) → (10, 45).
        assert_eq!(r.pts[0], (0.0, 50.0));
        assert_eq!(r.pts[2], (10.0, 45.0));
        let c = &d.shapes[1];
        assert_eq!(c.color, "#0000ff");
        let cx = c.pts.iter().map(|p| p.0).sum::<f64>() / c.pts.len() as f64;
        assert!((cx - 50.0).abs() < 0.2, "{cx}");
        let mut layers = BTreeMap::new();
        layers.insert("#ff0000".to_string(), Layer { power: 800.0, speed: 600.0, passes: 2, enabled: true });
        layers.insert("#0000ff".to_string(), Layer { power: 300.0, speed: 1500.0, passes: 1, enabled: false });
        let job = laser_gcode(&d, &layers, 1000.0, 3000.0);
        assert!(job.gcode.starts_with("; Maker's Notebook laser job\nG21 G90\nM4 S0\n"));
        assert!(job.gcode.contains("G1 X10 Y50 S800 F600"));
        assert_eq!(job.gcode.matches("; pass").count(), 2);
        assert!(!job.gcode.contains("S300"), "disabled layer skipped");
        assert!((job.cut_mm - 2.0 * 30.0).abs() < 1e-6, "{}", job.cut_mm); // rect perimeter 30 mm, twice
        assert!(job.gcode.trim_end().ends_with("M5 S0\nG0 X0 Y0"));
    }
}
