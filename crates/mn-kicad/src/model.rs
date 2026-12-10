//! Format-independent scene: items (footprints, symbols, tracks, wires…)
//! carrying absolute-coordinate shapes in millimetres.

use serde::Serialize;
use std::collections::{BTreeMap, HashMap};

pub type P = (f64, f64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DocKind {
    Pcb,
    Sch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Footprint,
    Symbol,
    Sheet,
    Track,
    Via,
    Zone,
    Graphic,
    Wire,
    Bus,
    Junction,
    Label,
    NoConnect,
}

impl Kind {
    /// Footprints, symbols and sheets are matched by name, the rest by geometry.
    pub fn keyed(self) -> bool {
        matches!(self, Kind::Footprint | Kind::Symbol | Kind::Sheet)
    }
    pub fn name(self) -> &'static str {
        match self {
            Kind::Footprint => "footprint",
            Kind::Symbol => "symbol",
            Kind::Sheet => "sheet",
            Kind::Track => "track",
            Kind::Via => "via",
            Kind::Zone => "zone",
            Kind::Graphic => "graphic",
            Kind::Wire => "wire",
            Kind::Bus => "bus",
            Kind::Junction => "junction",
            Kind::Label => "label",
            Kind::NoConnect => "no_connect",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Prim {
    /// Round-capped stroke.
    Line { a: P, b: P, w: f64 },
    /// Three-point arc.
    Arc { a: P, m: P, b: P, w: f64 },
    Circle { c: P, r: f64, w: f64, fill: bool },
    Poly { pts: Vec<P>, closed: bool, fill: bool, w: f64 },
    BoardText { p: P, s: String, size: f64, angle: f64, mirror: bool, align: i8 },
    Text { p: P, s: String, size: f64 },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    pub layer: String,
    pub prim: Prim,
}

#[derive(Debug, Clone)]
pub struct Item {
    pub kind: Kind,
    /// Reference designator (footprint/symbol), sheet name, or "" for geometry.
    pub key: String,
    pub value: String,
    /// Library id / footprint name.
    pub lib: String,
    pub uuid: String,
    pub at: P,
    pub rot: f64,
    /// Board side / primary layer.
    pub layer: String,
    /// Other properties (symbols, sheets).
    pub props: BTreeMap<String, String>,
    pub shapes: Vec<Shape>,
    /// PCB: nets of a footprint's pads, or the net of a track/via/zone.
    pub nets: Vec<String>,
}

impl Item {
    pub fn new(kind: Kind) -> Item {
        Item { kind, key: String::new(), value: String::new(), lib: String::new(), uuid: String::new(), at: (0.0, 0.0), rot: 0.0, layer: String::new(), props: BTreeMap::new(), shapes: Vec::new(), nets: Vec::new() }
    }

    pub fn bbox(&self) -> Option<[f64; 4]> {
        let mut bb: Option<[f64; 4]> = None;
        for s in &self.shapes {
            for p in s.prim.points() {
                let b = bb.get_or_insert([p.0, p.1, p.0, p.1]);
                b[0] = b[0].min(p.0);
                b[1] = b[1].min(p.1);
                b[2] = b[2].max(p.0);
                b[3] = b[3].max(p.1);
            }
        }
        bb
    }

    pub fn centre(&self) -> P {
        if self.kind.keyed() {
            return self.at;
        }
        self.bbox().map(|b| ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0)).unwrap_or(self.at)
    }

    /// Canonical geometry signature (0.001 mm resolution, endpoint order ignored).
    pub fn sig(&self) -> String {
        let r = |v: f64| (v * 1000.0).round() as i64;
        let mut out = format!("{}|{}|{}", self.kind.name(), self.layer, self.value);
        for s in &self.shapes {
            out.push('|');
            out.push_str(&s.layer);
            match &s.prim {
                Prim::Line { a, b, w } => {
                    let (a, b) = (( r(a.0), r(a.1)), (r(b.0), r(b.1)));
                    let (a, b) = if a <= b { (a, b) } else { (b, a) };
                    out.push_str(&format!("L{a:?}{b:?}{}", r(*w)));
                }
                Prim::Arc { a, m, b, w } => out.push_str(&format!("A{:?}{:?}{:?}{}", (r(a.0), r(a.1)), (r(m.0), r(m.1)), (r(b.0), r(b.1)), r(*w))),
                Prim::Circle { c, r: rad, w, fill } => out.push_str(&format!("C{:?}{}{}{fill}", (r(c.0), r(c.1)), r(*rad), r(*w))),
                Prim::Poly { pts, closed, fill, w } => {
                    out.push_str(&format!("P{closed}{fill}{}", r(*w)));
                    for p in pts {
                        out.push_str(&format!("{:?}", (r(p.0), r(p.1))));
                    }
                }
                Prim::BoardText { p, s, size, angle, mirror, align } => out.push_str(&format!("BT{:?}{s:?}/{}/{}/{mirror}/{align}", (r(p.0), r(p.1)), r(*size), r(*angle))),
                Prim::Text { p, s, size } => out.push_str(&format!("T{:?}{s}{}", (r(p.0), r(p.1)), r(*size))),
            }
        }
        out
    }
}

impl Prim {
    pub fn points(&self) -> Vec<P> {
        match self {
            Prim::Line { a, b, .. } => vec![*a, *b],
            Prim::Arc { a, m, b, .. } => vec![*a, *m, *b],
            Prim::Circle { c, r, .. } => vec![(c.0 - r, c.1 - r), (c.0 + r, c.1 + r)],
            Prim::Poly { pts, .. } => pts.clone(),
            Prim::BoardText { p, s, size, angle, mirror, align } => {
                let width = s.chars().count() as f64 * size * 0.61;
                let left = -width * (1.0 + f64::from(*align)) / 2.0;
                [left, left + width].into_iter().flat_map(|x| [-size, *size].map(|y| {
                    let q = rot_down((if *mirror { -x } else { x }, y), *angle);
                    (p.0 + q.0, p.1 + q.1)
                })).collect()
            }
            Prim::Text { p, .. } => vec![*p],
        }
    }
}

#[derive(Debug, Clone)]
pub struct Doc {
    pub kind: DocKind,
    pub items: Vec<Item>,
}

impl Doc {
    pub fn new(kind: DocKind, mut items: Vec<Item>) -> Doc {
        // Make keyed items unique: unannotated ("R?"), blank and duplicate
        // references fall back to the UUID.
        let mut seen: HashMap<(Kind, String), usize> = HashMap::new();
        for (i, it) in items.iter().enumerate() {
            if it.kind.keyed() && !it.key.is_empty() && !it.key.contains('?') {
                *seen.entry((it.kind, it.key.clone())).or_default() += 1;
            }
            let _ = i;
        }
        for (i, it) in items.iter_mut().enumerate() {
            if !it.kind.keyed() {
                continue;
            }
            let dup = seen.get(&(it.kind, it.key.clone())).copied().unwrap_or(0) != 1;
            if it.key.is_empty() || it.key.contains('?') || dup {
                let id = if it.uuid.is_empty() { format!("#{i}") } else { it.uuid.clone() };
                it.key = if it.key.is_empty() { id } else { format!("{} [{id}]", it.key) };
            }
        }
        Doc { kind, items }
    }

    /// Layers used by any shape, sorted.
    pub fn layers(&self) -> Vec<String> {
        let mut v: Vec<String> = self.items.iter().flat_map(|i| i.shapes.iter().map(|s| s.layer.clone())).collect();
        v.sort();
        v.dedup();
        v
    }
}

// ---- geometry helpers

/// Rotate `p` by `deg` the way KiCad does in its y-down board space.
pub fn rot_down(p: P, deg: f64) -> P {
    let a = deg.to_radians();
    let (s, c) = a.sin_cos();
    (p.0 * c + p.1 * s, p.1 * c - p.0 * s)
}

pub fn dist(a: P, b: P) -> f64 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

pub fn xy(n: &crate::sexpr::Node) -> Option<P> {
    Some((n.num_at(1)?, n.num_at(2)?))
}

pub fn pt(n: &crate::sexpr::Node, name: &str) -> Option<P> {
    n.find(name).and_then(xy)
}

pub fn pts(n: &crate::sexpr::Node) -> Vec<P> {
    n.find("pts").map(|p| p.find_all("xy").filter_map(xy).collect()).unwrap_or_default()
}

/// Stroke width from `(width w)` or `(stroke (width w) ..)`.
pub fn width_of(n: &crate::sexpr::Node, default: f64) -> f64 {
    n.find("width").and_then(|w| w.num_at(1)).or_else(|| n.find("stroke").and_then(|s| s.find("width")).and_then(|w| w.num_at(1))).unwrap_or(default)
}

pub fn filled(n: &crate::sexpr::Node) -> bool {
    match n.find("fill") {
        Some(f) => {
            let v = f.str_at(1).or_else(|| f.find("type").and_then(|t| t.str_at(1))).unwrap_or("none");
            !matches!(v, "none" | "no")
        }
        None => false,
    }
}
