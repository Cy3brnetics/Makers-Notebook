//! Shared drawing primitives and 2-D geometry helpers.

use serde::{Deserialize, Serialize};

pub type P = [f64; 2];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    #[default]
    Start,
    Middle,
    End,
}

/// A drawing primitive. Units depend on the context: breadboard pitch
/// units, KiCad symbol millimetres (y up) or board millimetres (y down).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Prim {
    Line {
        a: P,
        b: P,
        w: f64,
    },
    Rect {
        a: P,
        b: P,
        w: f64,
        fill: bool,
    },
    Circle {
        c: P,
        r: f64,
        w: f64,
        fill: bool,
    },
    Arc {
        a: P,
        m: P,
        b: P,
        w: f64,
    },
    Poly {
        pts: Vec<P>,
        w: f64,
        fill: bool,
        closed: bool,
    },
    Text {
        at: P,
        s: String,
        size: f64,
        anchor: Anchor,
    },
}

impl Prim {
    /// Map every point (rectangles become polygons so rotation works).
    pub fn map(&self, f: &dyn Fn(P) -> P) -> Prim {
        match self {
            Prim::Line { a, b, w } => Prim::Line {
                a: f(*a),
                b: f(*b),
                w: *w,
            },
            Prim::Rect { a, b, w, fill } => Prim::Poly {
                pts: [*a, [b[0], a[1]], *b, [a[0], b[1]]]
                    .into_iter()
                    .map(f)
                    .collect(),
                w: *w,
                fill: *fill,
                closed: true,
            },
            Prim::Circle { c, r, w, fill } => Prim::Circle {
                c: f(*c),
                r: *r,
                w: *w,
                fill: *fill,
            },
            Prim::Arc { a, m, b, w } => Prim::Arc {
                a: f(*a),
                m: f(*m),
                b: f(*b),
                w: *w,
            },
            Prim::Poly {
                pts,
                w,
                fill,
                closed,
            } => Prim::Poly {
                pts: pts.iter().map(|p| f(*p)).collect(),
                w: *w,
                fill: *fill,
                closed: *closed,
            },
            Prim::Text {
                at,
                s,
                size,
                anchor,
            } => Prim::Text {
                at: f(*at),
                s: s.clone(),
                size: *size,
                anchor: *anchor,
            },
        }
    }
    pub fn scale(&self, k: f64) -> Prim {
        let mut p = self.map(&|q| [q[0] * k, q[1] * k]);
        match &mut p {
            Prim::Line { w, .. } | Prim::Arc { w, .. } | Prim::Poly { w, .. } => *w *= k,
            Prim::Circle { r, w, .. } => {
                *r *= k;
                *w *= k
            }
            Prim::Text { size, .. } => *size *= k,
            Prim::Rect { w, .. } => *w *= k,
        }
        p
    }
    pub fn points(&self) -> Vec<P> {
        match self {
            Prim::Line { a, b, .. } => vec![*a, *b],
            Prim::Rect { a, b, .. } => vec![*a, *b],
            Prim::Circle { c, r, .. } => vec![[c[0] - r, c[1] - r], [c[0] + r, c[1] + r]],
            Prim::Arc { a, m, b, .. } => vec![*a, *m, *b],
            Prim::Poly { pts, .. } => pts.clone(),
            Prim::Text { at, s, size, .. } => vec![
                *at,
                [at[0] + s.chars().count() as f64 * size * 0.6, at[1] - size],
            ],
        }
    }
}

pub fn bbox_of(points: impl IntoIterator<Item = P>) -> Option<[f64; 4]> {
    let mut b: Option<[f64; 4]> = None;
    for p in points {
        let x = b.get_or_insert([p[0], p[1], p[0], p[1]]);
        x[0] = x[0].min(p[0]);
        x[1] = x[1].min(p[1]);
        x[2] = x[2].max(p[0]);
        x[3] = x[3].max(p[1]);
    }
    b
}

/// Rotate by `deg` counter-clockwise as seen on a y-down screen (KiCad's
/// board convention): (1, 0) at 90° becomes (0, -1).
pub fn rot_ccw(p: P, deg: f64) -> P {
    let d = ((deg % 360.0) + 360.0) % 360.0;
    if d.abs() < 1e-9 {
        return p;
    }
    if (d - 90.0).abs() < 1e-9 {
        return [p[1], -p[0]];
    }
    if (d - 180.0).abs() < 1e-9 {
        return [-p[0], -p[1]];
    }
    if (d - 270.0).abs() < 1e-9 {
        return [-p[1], p[0]];
    }
    let (s, c) = d.to_radians().sin_cos();
    [p[0] * c + p[1] * s, p[1] * c - p[0] * s]
}

pub fn add(a: P, b: P) -> P {
    [a[0] + b[0], a[1] + b[1]]
}
pub fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}
pub fn dist(a: P, b: P) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Distance from `p` to segment `a`-`b`.
pub fn seg_dist(p: P, a: P, b: P) -> f64 {
    let d = sub(b, a);
    let l2 = d[0] * d[0] + d[1] * d[1];
    if l2 < 1e-18 {
        return dist(p, a);
    }
    let t = (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / l2).clamp(0.0, 1.0);
    dist(p, [a[0] + t * d[0], a[1] + t * d[1]])
}

fn cross(o: P, a: P, b: P) -> f64 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

pub fn segs_intersect(a: P, b: P, c: P, d: P) -> bool {
    let d1 = cross(c, d, a);
    let d2 = cross(c, d, b);
    let d3 = cross(a, b, c);
    let d4 = cross(a, b, d);
    ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
}

pub fn seg_seg_dist(a: P, b: P, c: P, d: P) -> f64 {
    if segs_intersect(a, b, c, d) {
        return 0.0;
    }
    seg_dist(a, c, d)
        .min(seg_dist(b, c, d))
        .min(seg_dist(c, a, b))
        .min(seg_dist(d, a, b))
}

pub fn point_in_poly(p: P, poly: &[P]) -> bool {
    let mut inside = false;
    let n = poly.len();
    let mut j = n.wrapping_sub(1);
    for i in 0..n {
        let (a, b) = (poly[i], poly[j]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Copper (or any) shape for clearance maths: a capsule (segment with a
/// radius; a circle is a zero-length capsule) or a convex polygon.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Capsule { a: P, b: P, r: f64 },
    Poly(Vec<P>),
}

impl Shape {
    pub fn bbox(&self) -> [f64; 4] {
        match self {
            Shape::Capsule { a, b, r } => [
                a[0].min(b[0]) - r,
                a[1].min(b[1]) - r,
                a[0].max(b[0]) + r,
                a[1].max(b[1]) + r,
            ],
            Shape::Poly(p) => bbox_of(p.iter().copied()).unwrap_or([0.0; 4]),
        }
    }
    /// Distance from a point to the shape (0 inside).
    pub fn point_dist(&self, p: P) -> f64 {
        match self {
            Shape::Capsule { a, b, r } => (seg_dist(p, *a, *b) - r).max(0.0),
            Shape::Poly(pts) => {
                if point_in_poly(p, pts) {
                    return 0.0;
                }
                let n = pts.len();
                (0..n)
                    .map(|i| seg_dist(p, pts[i], pts[(i + 1) % n]))
                    .fold(f64::INFINITY, f64::min)
            }
        }
    }
    /// Edge-to-edge distance between two shapes (0 when they touch or overlap).
    pub fn dist(&self, o: &Shape) -> f64 {
        match (self, o) {
            (Shape::Capsule { a, b, r }, Shape::Capsule { a: c, b: d, r: r2 }) => {
                (seg_seg_dist(*a, *b, *c, *d) - r - r2).max(0.0)
            }
            (Shape::Capsule { a, b, r }, Shape::Poly(p))
            | (Shape::Poly(p), Shape::Capsule { a, b, r }) => {
                (poly_seg_dist(p, *a, *b) - r).max(0.0)
            }
            (Shape::Poly(p), Shape::Poly(q)) => {
                if p.iter().any(|x| point_in_poly(*x, q)) || q.iter().any(|x| point_in_poly(*x, p))
                {
                    return 0.0;
                }
                let n = q.len();
                (0..n)
                    .map(|i| poly_seg_dist(p, q[i], q[(i + 1) % n]))
                    .fold(f64::INFINITY, f64::min)
            }
        }
    }
}

fn poly_seg_dist(poly: &[P], a: P, b: P) -> f64 {
    if point_in_poly(a, poly) || point_in_poly(b, poly) {
        return 0.0;
    }
    let n = poly.len();
    (0..n)
        .map(|i| seg_seg_dist(a, b, poly[i], poly[(i + 1) % n]))
        .fold(f64::INFINITY, f64::min)
}

/// Round to a grid step.
pub fn snap(v: f64, step: f64) -> f64 {
    (v / step).round() * step
}

/// Round away float noise for files (0.001 mm resolution).
pub fn r3(v: f64) -> f64 {
    let x = (v * 1000.0).round() / 1000.0;
    if x == 0.0 {
        0.0
    } else {
        x
    }
}

/// Number for text output without trailing zeros: 1.5, 2, -0.254.
pub fn num(v: f64) -> String {
    let s = format!("{:.4}", r3(v));
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" {
        "0".into()
    } else {
        s.to_string()
    }
}
