//! SVG rendering: one document, or an old/new overlay coloured by change.

use crate::diff::{pair, Status};
use crate::model::*;
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt::Write;

#[derive(Debug, Clone)]
pub struct RenderOpts {
    /// Only draw these layers (empty = all).
    pub layers: Vec<String>,
    /// Pixels per millimetre for the SVG's width/height.
    pub scale: f64,
}

impl Default for RenderOpts {
    fn default() -> Self {
        RenderOpts { layers: Vec::new(), scale: 10.0 }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Rendered {
    pub svg: String,
    /// x0, y0, x1, y1 in mm.
    pub bounds: [f64; 4],
}

const UNCHANGED: &str = "#6b7280";
const REMOVED: &str = "#ef4444";
const ADDED: &str = "#22c55e";
const MODIFIED: &str = "#f59e0b";

fn layer_colour(layer: &str) -> &'static str {
    match layer {
        "F.Cu" => "#d04848",
        "B.Cu" => "#4d84d0",
        "Edge.Cuts" => "#e6e05a",
        "F.SilkS" | "F.Silkscreen" => "#e8e8e8",
        "B.SilkS" | "B.Silkscreen" => "#b394e0",
        "F.Fab" | "B.Fab" => "#9aa0a6",
        "F.CrtYd" | "B.CrtYd" => "#c080c0",
        l if l.ends_with(".Cu") => "#c8a64a",
        "Wire" => "#46b450",
        "Bus" => "#4a78d8",
        "Symbol" => "#e0a450",
        "Label" => "#5ab0e0",
        "Sheet" => "#b070e0",
        _ => "#8ca0b0",
    }
}

fn layer_order(layer: &str) -> u8 {
    match layer {
        "B.Cu" => 0,
        l if l.ends_with(".Cu") && l != "F.Cu" => 1,
        "F.Cu" => 2,
        "B.SilkS" | "B.Silkscreen" => 3,
        "F.SilkS" | "F.Silkscreen" => 4,
        "Edge.Cuts" => 5,
        _ => 3,
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn n(v: f64) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn arc_path(a: P, m: P, b: P) -> String {
    let d = 2.0 * (a.0 * (m.1 - b.1) + m.0 * (b.1 - a.1) + b.0 * (a.1 - m.1));
    if d.abs() < 1e-9 {
        return format!("M{} {}L{} {}", n(a.0), n(a.1), n(b.0), n(b.1));
    }
    let sq = |p: P| p.0 * p.0 + p.1 * p.1;
    let ux = (sq(a) * (m.1 - b.1) + sq(m) * (b.1 - a.1) + sq(b) * (a.1 - m.1)) / d;
    let uy = (sq(a) * (b.0 - m.0) + sq(m) * (a.0 - b.0) + sq(b) * (m.0 - a.0)) / d;
    let c = (ux, uy);
    let r = dist(c, a);
    let cross = (m.0 - a.0) * (b.1 - a.1) - (m.1 - a.1) * (b.0 - a.0);
    let sweep = cross > 0.0;
    let ang = |p: P| (p.1 - c.1).atan2(p.0 - c.0);
    let tau = std::f64::consts::TAU;
    let span = if sweep { (ang(b) - ang(a)).rem_euclid(tau) } else { (ang(a) - ang(b)).rem_euclid(tau) };
    format!("M{} {}A{} {} 0 {} {} {} {}", n(a.0), n(a.1), n(r), n(r), u8::from(span > std::f64::consts::PI), u8::from(sweep), n(b.0), n(b.1))
}

fn element(prim: &Prim, out: &mut String, zone: bool) {
    match prim {
        Prim::Line { a, b, w } => {
            let _ = write!(out, "<path d=\"M{} {}L{} {}\" fill=\"none\" stroke-width=\"{}\"/>", n(a.0), n(a.1), n(b.0), n(b.1), n(w.max(0.08)));
        }
        Prim::Arc { a, m, b, w } => {
            let _ = write!(out, "<path d=\"{}\" fill=\"none\" stroke-width=\"{}\"/>", arc_path(*a, *m, *b), n(w.max(0.08)));
        }
        Prim::Circle { c, r, w, fill } => {
            if *fill {
                let _ = write!(out, "<circle cx=\"{}\" cy=\"{}\" r=\"{}\" stroke=\"none\"/>", n(c.0), n(c.1), n(*r));
            } else {
                let _ = write!(out, "<circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"none\" stroke-width=\"{}\"/>", n(c.0), n(c.1), n(*r), n(w.max(0.08)));
            }
        }
        Prim::Poly { pts, closed, fill, w } => {
            let mut d = String::new();
            for (i, p) in pts.iter().enumerate() {
                let _ = write!(d, "{}{} {}", if i == 0 { "M" } else { "L" }, n(p.0), n(p.1));
            }
            if *closed {
                d.push('Z');
            }
            if *fill && zone {
                let _ = write!(out, r#"<path d="{d}" fill-rule="evenodd" fill-opacity="0.45" stroke="none"/>"#);
            } else if *fill {
                let _ = write!(out, "<path d=\"{d}\" fill-opacity=\"0.45\" stroke-width=\"{}\"/>", n(w.max(0.08)));
            } else {
                let _ = write!(out, "<path d=\"{d}\" fill=\"none\" stroke-width=\"{}\"/>", n(w.max(0.08)));
            }
        }
        Prim::BoardText { p, s, size, angle, mirror, align } => {
            let anchor = match align { -1 => "start", 1 => "end", _ => "middle" };
            let flip = if *mirror { -1 } else { 1 };
            let _ = write!(out, r#"<text transform="translate({} {}) rotate({}) scale({flip} 1)" text-anchor="{anchor}" dominant-baseline="central" font-size="{}" stroke="none">{}</text>"#, n(p.0), n(p.1), n(-angle), n(*size), esc(s));
        }
        Prim::Text { p, s, size } => {
            let _ = write!(out, "<text x=\"{}\" y=\"{}\" font-size=\"{}\" stroke=\"none\">{}</text>", n(p.0), n(p.1), n(*size), esc(s));
        }
    }
}

/// Group key: (draw order, colour, style: 0 solid, 1 ghost).
type Groups = BTreeMap<(u8, &'static str, u8), String>;

struct Scene<'a> {
    opts: &'a RenderOpts,
    groups: Groups,
    bounds: Option<[f64; 4]>,
}

impl Scene<'_> {
    fn visible(&self, s: &Shape) -> bool {
        self.opts.layers.is_empty() || self.opts.layers.iter().any(|l| l == &s.layer)
    }

    fn add(&mut self, item: &Item, order: u8, colour: Option<&'static str>, ghost: bool, mark: Option<&'static str>) {
        let mut local: Option<[f64; 4]> = None;
        for s in &item.shapes {
            if !self.visible(s) {
                continue;
            }
            for p in s.prim.points() {
                let b = self.bounds.get_or_insert([p.0, p.1, p.0, p.1]);
                b[0] = b[0].min(p.0);
                b[1] = b[1].min(p.1);
                b[2] = b[2].max(p.0);
                b[3] = b[3].max(p.1);
                let l = local.get_or_insert([p.0, p.1, p.0, p.1]);
                l[0] = l[0].min(p.0);
                l[1] = l[1].min(p.1);
                l[2] = l[2].max(p.0);
                l[3] = l[3].max(p.1);
            }
            let c = colour.unwrap_or_else(|| layer_colour(&s.layer));
            let o = if colour.is_some() { order } else { layer_order(&s.layer) * 2 + u8::from(item.kind != Kind::Zone) };
            let g = self.groups.entry((o, c, u8::from(ghost))).or_default();
            element(&s.prim, g, item.kind == Kind::Zone);
        }
        // Dashed box + label around changed parts so small ones stand out.
        if let (Some(c), Some(l)) = (mark, local) {
            if item.kind.keyed() && !ghost {
                let pad = 0.5;
                let g = self.groups.entry((order, c, 2)).or_default();
                let _ = write!(g, "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"none\" stroke-width=\"0.12\" stroke-dasharray=\"0.6 0.4\"/>", n(l[0] - pad), n(l[1] - pad), n(l[2] - l[0] + 2.0 * pad), n(l[3] - l[1] + 2.0 * pad));
                if !item.key.is_empty() {
                    let _ = write!(g, "<text x=\"{}\" y=\"{}\" font-size=\"1.4\" stroke=\"none\">{}</text>", n(l[0] - pad), n(l[1] - pad - 0.3), esc(&item.key));
                }
            }
        }
    }
}

fn finish(sc: Scene, kind: DocKind, scale: f64) -> Rendered {
    let mut b = sc.bounds.unwrap_or([0.0, 0.0, 10.0, 10.0]);
    let m = 3.0;
    b = [b[0] - m, b[1] - m, b[2] + m, b[3] + m];
    let (w, h) = (b[2] - b[0], b[3] - b[1]);
    let mut svg = String::new();
    let _ = write!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{} {} {} {}\" width=\"{}\" height=\"{}\" font-family=\"monospace\" data-kind=\"{}\">",
        n(b[0]), n(b[1]), n(w), n(h), n(w * scale), n(h * scale),
        if kind == DocKind::Pcb { "pcb" } else { "sch" }
    );
    let _ = write!(svg, "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"#14171c\"/>", n(b[0]), n(b[1]), n(w), n(h));
    for ((_, colour, style), body) in &sc.groups {
        let extra = match style {
            1 => " opacity=\"0.35\" stroke-dasharray=\"0.5 0.3\"",
            2 => "",
            _ => " opacity=\"0.9\"",
        };
        let _ = write!(svg, "<g fill=\"{colour}\" stroke=\"{colour}\" stroke-linecap=\"round\" stroke-linejoin=\"round\"{extra}>{body}</g>");
    }
    svg.push_str("</svg>");
    Rendered { svg, bounds: b }
}

/// Render one document, coloured by layer.
pub fn render_doc(doc: &Doc, opts: &RenderOpts) -> Rendered {
    let mut sc = Scene { opts, groups: Groups::new(), bounds: None };
    for it in &doc.items {
        sc.add(it, 0, None, false, None);
    }
    finish(sc, doc.kind, opts.scale)
}

/// Overlay old and new: unchanged grey, removed red, added green, modified
/// amber (with the old position as a faint dashed ghost).
pub fn render_diff(old: &Doc, new: &Doc, opts: &RenderOpts) -> Rendered {
    let mut sc = Scene { opts, groups: Groups::new(), bounds: None };
    for e in pair(old, new) {
        let (o, nw) = (e.old.map(|i| &old.items[i]), e.new.map(|j| &new.items[j]));
        match e.status {
            Status::Unchanged => sc.add(nw.expect("new"), 0, Some(UNCHANGED), false, None),
            Status::Removed => sc.add(o.expect("old"), 1, Some(REMOVED), false, Some(REMOVED)),
            Status::Added => sc.add(nw.expect("new"), 2, Some(ADDED), false, Some(ADDED)),
            Status::Modified => {
                sc.add(o.expect("old"), 0, Some(MODIFIED), true, None);
                sc.add(nw.expect("new"), 3, Some(MODIFIED), false, Some(MODIFIED));
            }
        }
    }
    finish(sc, new.kind, opts.scale)
}
