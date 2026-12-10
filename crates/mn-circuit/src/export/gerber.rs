//! Gerber RS-274X (X2 attributes, 4.6 mm format) and Excellon drill for
//! 2-layer boards: copper top/bottom, mask top/bottom, silkscreen top,
//! paste top (SMD), edge cuts, and one plated drill file. Coordinates follow
//! KiCad's plots: x as on the board, y negated.

use crate::font;
use crate::geom::{add, rot_ccw, Prim, P};
use crate::library::PadShape;
use crate::model::{Circuit, Layer};
use crate::place::WorldPad;
use std::collections::BTreeMap;
use std::fmt::Write;

struct Gbr {
    apertures: BTreeMap<String, u32>,
    body: String,
    current: Option<u32>,
}

fn c6(v: f64) -> i64 {
    (v * 1e6).round() as i64
}

impl Gbr {
    fn new() -> Gbr {
        Gbr {
            apertures: BTreeMap::new(),
            body: String::new(),
            current: None,
        }
    }
    fn ap(&mut self, def: String) -> u32 {
        let n = self.apertures.len() as u32 + 10;
        let d = *self.apertures.entry(def).or_insert(n);
        if self.current != Some(d) {
            let _ = writeln!(self.body, "D{d}*");
            self.current = Some(d);
        }
        d
    }
    fn xy(p: P) -> String {
        format!("X{}Y{}", c6(p[0]), c6(-p[1]))
    }
    fn flash(&mut self, def: String, p: P) {
        self.ap(def);
        let _ = writeln!(self.body, "{}D03*", Self::xy(p));
    }
    fn line(&mut self, a: P, b: P, w: f64) {
        self.ap(format!("C,{:.6}", w.max(0.01)));
        let _ = writeln!(self.body, "{}D02*\n{}D01*", Self::xy(a), Self::xy(b));
    }
    fn region(&mut self, pts: &[P]) {
        if pts.len() < 3 {
            return;
        }
        self.body.push_str("G36*\n");
        let _ = writeln!(self.body, "{}D02*", Self::xy(pts[0]));
        for p in &pts[1..] {
            let _ = writeln!(self.body, "{}D01*", Self::xy(*p));
        }
        let _ = writeln!(self.body, "{}D01*\nG37*", Self::xy(pts[0]));
    }
    /// A pad, grown by `grow` on each side.
    fn pad(&mut self, d: &WorldPad, grow: f64) {
        let (w, h) = (d.size[0] + 2.0 * grow, d.size[1] + 2.0 * grow);
        let r = ((d.rot % 360.0) + 360.0) % 360.0;
        let quarter = (r / 90.0).round() * 90.0;
        let (w2, h2) = if (quarter as i64 / 90) % 2 == 1 {
            (h, w)
        } else {
            (w, h)
        };
        match d.shape {
            PadShape::Circle => self.flash(format!("C,{:.6}", w), d.at),
            _ if (r - quarter).abs() > 0.01 => {
                let pts: Vec<P> = [
                    [-w / 2.0, -h / 2.0],
                    [w / 2.0, -h / 2.0],
                    [w / 2.0, h / 2.0],
                    [-w / 2.0, h / 2.0],
                ]
                .into_iter()
                .map(|p| add(d.at, rot_ccw(p, d.rot)))
                .collect();
                self.region(&pts);
            }
            PadShape::Oval => self.flash(format!("O,{:.6}X{:.6}", w2, h2), d.at),
            PadShape::Rect | PadShape::RoundRect => {
                self.flash(format!("R,{:.6}X{:.6}", w2, h2), d.at)
            }
        }
    }
    fn finish(self, name: &str, function: &str, polarity: &str) -> String {
        let mut o = String::new();
        let _ = writeln!(
            o,
            "%TF.GenerationSoftware,mn-circuit,{}*%",
            env!("CARGO_PKG_VERSION")
        );
        let _ = writeln!(
            o,
            "%TF.ProjectId,{},0,1*%",
            name.replace([',', '*', '%'], "_")
        );
        o.push_str("%TF.SameCoordinates,Original*%\n");
        let _ = writeln!(o, "%TF.FileFunction,{function}*%");
        let _ = writeln!(o, "%TF.FilePolarity,{polarity}*%");
        o.push_str("%FSLAX46Y46*%\n%MOMM*%\n%LPD*%\nG01*\n");
        let mut aps: Vec<(&String, &u32)> = self.apertures.iter().collect();
        aps.sort_by_key(|x| *x.1);
        for (def, d) in aps {
            let _ = writeln!(o, "%ADD{d}{def}*%");
        }
        o.push_str(&self.body);
        o.push_str("M02*\n");
        o
    }
}

fn copper(c: &Circuit, layer: Layer) -> Gbr {
    let mut g = Gbr::new();
    for p in &c.parts {
        for d in c.pads_world(p) {
            // Every pad on this layer, mechanical ones included (they keep their annulus).
            if d.layers.contains(&layer) {
                g.pad(&d, 0.0);
            }
        }
    }
    for t in c.pcb.traces.iter().filter(|t| t.layer == layer) {
        for s in t.pts.windows(2) {
            g.line(s[0], s[1], t.w);
        }
    }
    for v in &c.pcb.vias {
        g.flash(format!("C,{:.6}", v.d), v.at);
    }
    for (pts, _) in crate::export::pour_fill(c, layer) {
        g.region(&pts);
    }
    g
}

fn mask(c: &Circuit, layer: Layer) -> Gbr {
    let mut g = Gbr::new();
    for p in &c.parts {
        for d in c.pads_world(p) {
            if d.layers.contains(&layer) {
                g.pad(&d, c.pcb.rules.mask_expansion);
            }
        }
    }
    g
}

fn paste(c: &Circuit) -> Gbr {
    let mut g = Gbr::new();
    for p in &c.parts {
        for d in c.pads_world(p).into_iter().filter(|d| d.drill.is_none()) {
            g.pad(&d, 0.0);
        }
    }
    g
}

fn silk(c: &Circuit) -> Gbr {
    let mut g = Gbr::new();
    let w = 0.15;
    for p in &c.parts {
        let Some(pl) = &p.pcb else { continue };
        let d = p.def();
        let tf = |q: P| add([pl.x, pl.y], rot_ccw(q, pl.rot));
        for s in &d.footprint.silk {
            match s.map(&tf) {
                Prim::Poly { pts, closed, .. } => {
                    for k in 0..pts.len() - usize::from(!closed) {
                        g.line(pts[k], pts[(k + 1) % pts.len()], w);
                    }
                }
                Prim::Line { a, b, .. } => g.line(a, b, w),
                _ => {}
            }
        }
        // Reference designator above the courtyard, reading left to right.
        let k = c.courtyard(p).unwrap();
        let top = k.iter().map(|q| q[1]).fold(f64::INFINITY, f64::min);
        let cx = k.iter().map(|q| q[0]).sum::<f64>() / 4.0;
        let h = 1.0;
        let wd = font::width(&p.reference, h);
        let at = [cx - wd / 2.0, (top - h - 0.4).max(0.3)];
        for (a, b) in font::strokes(&p.reference, at, h) {
            g.line(a, b, w);
        }
    }
    g
}

fn edge(c: &Circuit) -> Gbr {
    let mut g = Gbr::new();
    if let Some(b) = &c.pcb.board {
        let pts = [[0.0, 0.0], [b.w, 0.0], [b.w, b.h], [0.0, b.h]];
        for i in 0..4 {
            g.line(pts[i], pts[(i + 1) % 4], 0.1);
        }
    }
    g
}

/// Excellon drill file (plated holes: pads and vias).
pub fn drill(c: &Circuit) -> String {
    let mut holes: BTreeMap<i64, Vec<P>> = BTreeMap::new();
    for p in &c.parts {
        for d in c.pads_world(p) {
            if let Some(dr) = d.drill {
                holes
                    .entry((dr * 1000.0).round() as i64)
                    .or_default()
                    .push(d.at);
            }
        }
    }
    for v in &c.pcb.vias {
        holes
            .entry((v.drill * 1000.0).round() as i64)
            .or_default()
            .push(v.at);
    }
    let mut o = String::from("M48\n; DRILL file {mn-circuit} plated holes\n; FORMAT={-:-/ absolute / metric / decimal}\nFMAT,2\nMETRIC\n");
    for (i, d) in holes.keys().enumerate() {
        let _ = writeln!(o, "T{}C{:.3}", i + 1, *d as f64 / 1000.0);
    }
    o.push_str("%\nG90\nG05\n");
    for (i, pts) in holes.values().enumerate() {
        let _ = writeln!(o, "T{}", i + 1);
        for p in pts {
            let _ = writeln!(o, "X{}Y{}", crate::geom::num(p[0]), crate::geom::num(-p[1]));
        }
    }
    o.push_str("T0\nM30\n");
    o
}

/// Every fabrication file: (file name, contents).
pub fn gerbers(c: &Circuit) -> Vec<(String, String)> {
    let n = &c.name;
    vec![
        (
            format!("{n}-F_Cu.gtl"),
            copper(c, Layer::Top).finish(n, "Copper,L1,Top", "Positive"),
        ),
        (
            format!("{n}-B_Cu.gbl"),
            copper(c, Layer::Bottom).finish(n, "Copper,L2,Bot", "Positive"),
        ),
        (
            format!("{n}-F_Mask.gts"),
            mask(c, Layer::Top).finish(n, "Soldermask,Top", "Negative"),
        ),
        (
            format!("{n}-B_Mask.gbs"),
            mask(c, Layer::Bottom).finish(n, "Soldermask,Bot", "Negative"),
        ),
        (
            format!("{n}-F_Silkscreen.gto"),
            silk(c).finish(n, "Legend,Top", "Positive"),
        ),
        (
            format!("{n}-F_Paste.gtp"),
            paste(c).finish(n, "Paste,Top", "Positive"),
        ),
        (
            format!("{n}-Edge_Cuts.gm1"),
            edge(c).finish(n, "Profile,NP", "Positive"),
        ),
        (format!("{n}.drl"), drill(c)),
    ]
}
