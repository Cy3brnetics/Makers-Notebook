//! Where pins are in each view: breadboard holes, schematic pin ends, board pads.

use crate::geom::{add, rot_ccw, P};
use crate::library::{PadShape, PartDef};
use crate::model::{Circuit, Layer, Part};
use serde::Serialize;

/// Breadboard pin offsets (canonical orientation) with a lead span applied.
pub fn bb_offsets(def: &PartDef, span: Option<i32>) -> Vec<(String, Option<P>)> {
    def.pins
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mut o = p.bb;
            if let (Some(st), Some(s), Some(_)) = (&def.bb.stretch, span, o) {
                if i == 1 {
                    let s = s.clamp(st.min, st.max);
                    o = Some([s as f64, 0.0]);
                }
            }
            (p.num.clone(), o)
        })
        .collect()
}

#[derive(Debug, Clone, Serialize)]
pub struct WorldPad {
    pub part: String,
    pub pad: String,
    pub at: P,
    pub shape: PadShape,
    pub size: P,
    /// Absolute rotation, degrees.
    pub rot: f64,
    pub drill: Option<f64>,
    pub layers: Vec<Layer>,
}

impl WorldPad {
    /// Copper outline for clearance maths.
    pub fn shape(&self) -> crate::geom::Shape {
        use crate::geom::Shape;
        let (w, h) = (self.size[0], self.size[1]);
        match self.shape {
            PadShape::Circle => Shape::Capsule {
                a: self.at,
                b: self.at,
                r: w / 2.0,
            },
            PadShape::Oval => {
                let (long, short) = (w.max(h), w.min(h));
                let half = (long - short) / 2.0;
                let d = rot_ccw(if w >= h { [half, 0.0] } else { [0.0, half] }, self.rot);
                Shape::Capsule {
                    a: [self.at[0] - d[0], self.at[1] - d[1]],
                    b: [self.at[0] + d[0], self.at[1] + d[1]],
                    r: short / 2.0,
                }
            }
            _ => Shape::Poly(
                [
                    [-w / 2.0, -h / 2.0],
                    [w / 2.0, -h / 2.0],
                    [w / 2.0, h / 2.0],
                    [-w / 2.0, h / 2.0],
                ]
                .into_iter()
                .map(|p| add(self.at, rot_ccw(p, self.rot)))
                .collect(),
            ),
        }
    }
}

impl Circuit {
    /// World positions (pitches) of a part's breadboard legs.
    pub fn bb_pins(&self, p: &Part) -> Vec<(String, P)> {
        let Some(bb) = &p.bb else { return vec![] };
        bb_offsets(p.def(), bb.span)
            .into_iter()
            .filter_map(|(n, o)| o.map(|o| (n, add([bb.x, bb.y], rot_ccw(o, bb.rot as f64)))))
            .collect()
    }

    /// The hole under a world position: (board id, hole id).
    pub fn hole_at(&self, w: P) -> Option<(String, String)> {
        for b in &self.breadboard.boards {
            if let Some(h) = b.layout().hole_at(w[0] - b.x, w[1] - b.y) {
                return Some((b.id.clone(), h));
            }
        }
        None
    }

    /// World position of a hole.
    pub fn hole_pos(&self, board: &str, hole: &str) -> Option<P> {
        let b = self.board(board)?;
        let (x, y) = b.layout().hole_pos(hole)?;
        Some([b.x + x, b.y + y])
    }

    /// Schematic connection points of a part's pins: (pin num, point, outward unit vector).
    pub fn sch_pins(&self, p: &Part) -> Vec<(String, P, P)> {
        let Some(s) = &p.sch else { return vec![] };
        let def = p.def();
        def.pins
            .iter()
            .filter_map(|pin| {
                let sp = def.symbol.pins.iter().find(|x| x.pad == pin.pad)?;
                let at = add([s.x, s.y], rot_ccw([sp.at[0], -sp.at[1]], s.rot as f64));
                let d = (sp.dir as f64).to_radians();
                let out = rot_ccw([-d.cos(), d.sin()], s.rot as f64);
                Some((
                    pin.num.clone(),
                    [crate::geom::r3(at[0]), crate::geom::r3(at[1])],
                    [out[0].round(), out[1].round()],
                ))
            })
            .collect()
    }

    pub fn sch_pin(&self, part: &str, pin: &str) -> Option<(P, P)> {
        let p = self.part(part)?;
        self.sch_pins(p)
            .into_iter()
            .find(|(n, _, _)| n == pin)
            .map(|(_, a, d)| (a, d))
    }

    /// Pads of a placed footprint in board coordinates.
    pub fn pads_world(&self, p: &Part) -> Vec<WorldPad> {
        let Some(pl) = &p.pcb else { return vec![] };
        let def = p.def();
        def.footprint
            .pads
            .iter()
            .map(|d| WorldPad {
                part: p.reference.clone(),
                pad: d.num.clone(),
                at: add([pl.x, pl.y], rot_ccw(d.at, pl.rot)),
                shape: d.shape,
                size: d.size,
                rot: pl.rot + d.rot,
                drill: d.drill,
                layers: if d.drill.is_some() {
                    vec![Layer::Top, Layer::Bottom]
                } else {
                    vec![Layer::Top]
                },
            })
            .collect()
    }

    /// Courtyard of a placed footprint as a polygon (board mm).
    pub fn courtyard(&self, p: &Part) -> Option<Vec<P>> {
        let pl = p.pcb.as_ref()?;
        let c = p.def().footprint.courtyard;
        Some(
            [[c[0], c[1]], [c[2], c[1]], [c[2], c[3]], [c[0], c[3]]]
                .into_iter()
                .map(|q| add([pl.x, pl.y], rot_ccw(q, pl.rot)))
                .collect(),
        )
    }
}
