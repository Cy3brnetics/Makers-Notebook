//! Breadboard → PCB: footprints placed from their breadboard positions
//! (relative arrangement kept, compacted onto the board, connectors pushed to
//! the nearest edge, overlaps removed), an outline (fitted or given), and the
//! copper model shared by the router, DRC and exporters.

use crate::geom::{add, bbox_of, rot_ccw, Shape, P};
use crate::library::Category;
use crate::model::{Circuit, Layer, Outline, PcbPlace, PinRef};
use crate::netlist::Netlist;
use crate::{OpError, Origin};
use std::collections::HashMap;

/// Rotated courtyard of a part around its origin: (x0, y0, x1, y1).
fn court(c: &Circuit, r: &str, rot: f64) -> [f64; 4] {
    let k = c.part(r).unwrap().def().footprint.courtyard;
    bbox_of(
        [[k[0], k[1]], [k[2], k[1]], [k[2], k[3]], [k[0], k[3]]]
            .into_iter()
            .map(|p| rot_ccw(p, rot)),
    )
    .unwrap()
}

fn overlaps(a: [f64; 4], b: [f64; 4], gap: f64) -> bool {
    a[0] < b[2] + gap && b[0] < a[2] + gap && a[1] < b[3] + gap && b[1] < a[3] + gap
}

type Placed = (Vec<[f64; 4]>, HashMap<String, (P, f64)>, Vec<String>);

/// Place courtyards without overlap; returns rectangles, positions, and the
/// references that did not fit (parked beside the board).
fn legalise(
    c: &Circuit,
    want: &[(String, P, f64)],
    bw: f64,
    bh: f64,
    margin: f64,
    gap: f64,
    pack: bool,
) -> Placed {
    let mut order: Vec<usize> = (0..want.len()).collect();
    order.sort_by(|a, b| {
        let area = |i: usize| {
            let k = court(c, &want[i].0, want[i].2);
            (k[2] - k[0]) * (k[3] - k[1])
        };
        area(*b).partial_cmp(&area(*a)).unwrap().then(a.cmp(b))
    });
    let step = 0.635;
    let mut placed: Vec<[f64; 4]> = Vec::new();
    let mut result: HashMap<String, (P, f64)> = HashMap::new();
    let mut outside = 0.0;
    let mut lost = Vec::new();
    for i in order {
        let (r, centre, rot0) = want[i].clone();
        let mut best: Option<(f64, [f64; 4], P, f64)> = None;
        for rot in [rot0, rot0 + 90.0, rot0 + 270.0, rot0 + 180.0] {
            let k = court(c, &r, rot);
            let (hw, hh) = ((k[2] - k[0]) / 2.0, (k[3] - k[1]) / 2.0);
            // Grid positions plus positions touching the edges and the placed parts.
            let mut xs: Vec<f64> = (0..=(bw / step) as i64).map(|i| i as f64 * step).collect();
            let mut ys: Vec<f64> = (0..=(bh / step) as i64).map(|i| i as f64 * step).collect();
            xs.extend([margin + hw, bw - margin - hw]);
            ys.extend([margin + hh, bh - margin - hh]);
            for q in &placed {
                xs.extend([q[2] + gap + hw + 1e-6, q[0] - gap - hw - 1e-6]);
                ys.extend([q[3] + gap + hh + 1e-6, q[1] - gap - hh - 1e-6]);
            }
            for &x in &xs {
                for &y in &ys {
                    let p = [x, y];
                    if !(p[0] - hw >= margin - 1e-9
                        && p[0] + hw <= bw - margin + 1e-9
                        && p[1] - hh >= margin - 1e-9
                        && p[1] + hh <= bh - margin + 1e-9)
                    {
                        continue;
                    }
                    let rect = [p[0] - hw, p[1] - hh, p[0] + hw, p[1] + hh];
                    // Pack: top-left first; otherwise nearest to the breadboard-derived spot (rotation changes cost a little).
                    let score = if pack {
                        rect[1] * 1000.0 + rect[0]
                    } else {
                        crate::geom::dist(p, centre) + if rot == rot0 { 0.0 } else { 3.0 }
                    };
                    if best.as_ref().map(|b| score < b.0).unwrap_or(true)
                        && placed.iter().all(|q| !overlaps(rect, *q, gap))
                    {
                        let off = [(k[0] + k[2]) / 2.0, (k[1] + k[3]) / 2.0];
                        best = Some((
                            score,
                            rect,
                            [
                                crate::geom::r3(p[0] - off[0]),
                                crate::geom::r3(p[1] - off[1]),
                            ],
                            ((rot % 360.0) + 360.0) % 360.0,
                        ));
                    }
                }
            }
        }
        let f = match best {
            Some((_, rect, at, rot)) => {
                placed.push(rect);
                (at, rot)
            }
            None => {
                lost.push(r.clone());
                let k = court(c, &r, rot0);
                outside += k[2] - k[0] + 2.0;
                ([bw + outside - k[2], bh / 2.0], rot0)
            }
        };
        result.insert(r, f);
    }
    (placed, result, lost)
}

/// What [`convert`] did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Converted {
    /// Every footprint placed (references, in part order).
    pub placed: Vec<String>,
    /// Footprints that did not fit inside a given outline and were parked to
    /// its right (sorted). Always empty when the outline is fitted.
    pub off_board: Vec<String>,
}

/// Place every footprint and set the outline. `size` = (w, h) mm, or fit.
pub fn convert(
    c: &mut Circuit,
    size: Option<(f64, f64)>,
    actor: &Origin,
) -> Result<Converted, OpError> {
    if c.parts.is_empty() {
        return Err(OpError::msg("nothing to convert: place some parts first"));
    }
    let tool = Origin::tool("pcb-convert");
    // Desired centres (mm) and rotations.
    let mut want: Vec<(String, P, f64)> = Vec::new();
    for (i, p) in c.parts.iter().enumerate() {
        let pins = c.bb_pins(p);
        let (centre, rot) = if !pins.is_empty() {
            let b = bbox_of(pins.iter().map(|x| x.1)).unwrap();
            (
                [(b[0] + b[2]) / 2.0 * 2.54, (b[1] + b[3]) / 2.0 * 2.54],
                p.bb.as_ref().unwrap().rot as f64,
            )
        } else if let Some(s) = &p.sch {
            ([s.x * 0.6, s.y * 0.6], 0.0)
        } else {
            ([(i % 6) as f64 * 15.0, (i / 6) as f64 * 15.0], 0.0)
        };
        want.push((p.reference.clone(), centre, rot));
    }
    let margin = c.pcb.rules.edge_clearance + 1.0;
    let gap = 0.6;
    let (bw, bh) = match size {
        Some((w, h)) => (w, h),
        None => {
            let area: f64 = want
                .iter()
                .map(|(r, _, rot)| {
                    let k = court(c, r, *rot);
                    (k[2] - k[0] + gap) * (k[3] - k[1] + gap)
                })
                .sum();
            let side = (area * 3.0).sqrt().max(30.0);
            (side * 1.4, side)
        }
    };
    // Fit the arrangement into the board (scale down only).
    let ext: Vec<[f64; 4]> = want
        .iter()
        .map(|(r, p, rot)| {
            let k = court(c, r, *rot);
            [
                p[0] - (k[2] - k[0]) / 2.0,
                p[1] - (k[3] - k[1]) / 2.0,
                p[0] + (k[2] - k[0]) / 2.0,
                p[1] + (k[3] - k[1]) / 2.0,
            ]
        })
        .collect();
    let all = bbox_of(ext.iter().flat_map(|e| [[e[0], e[1]], [e[2], e[3]]])).unwrap();
    let (iw, ih) = (bw - 2.0 * margin, bh - 2.0 * margin);
    let s = (iw / (all[2] - all[0]).max(1.0))
        .min(ih / (all[3] - all[1]).max(1.0))
        .min(1.0);
    let cx = (all[0] + all[2]) / 2.0;
    let cy = (all[1] + all[3]) / 2.0;
    for w in want.iter_mut() {
        w.1 = [bw / 2.0 + (w.1[0] - cx) * s, bh / 2.0 + (w.1[1] - cy) * s];
    }
    // Connectors go to the nearest edge.
    for w in want.iter_mut() {
        let p = c.part(&w.0).unwrap();
        if p.def().category == Category::Connector
            || p.part == "lipo-jst"
            || p.part == "battery-18650"
        {
            let k = court(c, &w.0, w.2);
            let (hw, hh) = ((k[2] - k[0]) / 2.0, (k[3] - k[1]) / 2.0);
            let d = [
                w.1[0] - margin,
                bw - margin - w.1[0],
                w.1[1] - margin,
                bh - margin - w.1[1],
            ];
            let i = (0..4)
                .min_by(|a, b| d[*a].partial_cmp(&d[*b]).unwrap())
                .unwrap();
            match i {
                0 => w.1[0] = margin + hw,
                1 => w.1[0] = bw - margin - hw,
                2 => w.1[1] = margin + hh,
                _ => w.1[1] = bh - margin - hh,
            }
        }
    }
    // Legalise: big parts first, nearest free spot on a 0.635 mm grid. If
    // that strands a part, pack again from the top-left corner (bottom-left
    // heuristic), which fills tight boards better.
    // Courtyards (module bodies) may reach the edge of a given outline; only
    // copper needs the edge clearance, and pads sit well inside the bodies.
    let cmargin = if size.is_some() { 0.0 } else { margin };
    let (mut placed, mut result, mut lost) = legalise(c, &want, bw, bh, cmargin, gap, false);
    if !lost.is_empty() {
        let second = legalise(c, &want, bw, bh, cmargin, gap, true);
        if second.2.len() < lost.len() {
            (placed, result, lost) = second;
        }
    }
    lost.sort();
    // Fitted outline: crop to what was placed.
    let (mut w, mut h) = (bw, bh);
    if size.is_none() {
        let b = bbox_of(placed.iter().flat_map(|e| [[e[0], e[1]], [e[2], e[3]]])).unwrap();
        let dx = margin - b[0];
        let dy = margin - b[1];
        for v in result.values_mut() {
            v.0 = [crate::geom::r3(v.0[0] + dx), crate::geom::r3(v.0[1] + dy)];
        }
        w = ((b[2] - b[0]) + 2.0 * margin).ceil();
        h = ((b[3] - b[1]) + 2.0 * margin).ceil();
    }
    let mut out = Vec::new();
    for p in c.parts.iter_mut() {
        let (at, rot) = result[&p.reference];
        p.pcb = Some(PcbPlace {
            x: at[0],
            y: at[1],
            rot,
            locked: false,
            origin: tool.clone(),
            edited: None,
        });
        out.push(p.reference.clone());
    }
    c.pcb.board = Some(Outline {
        w,
        h,
        origin: if size.is_some() { actor.clone() } else { tool },
    });
    c.pcb.traces.clear();
    c.pcb.vias.clear();
    Ok(Converted {
        placed: out,
        off_board: lost,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Pad,
    Track,
    Via,
}

/// One piece of copper.
#[derive(Debug, Clone)]
pub struct Copper {
    pub net: String,
    /// None = both layers (THT pads and vias).
    pub layer: Option<Layer>,
    pub shape: Shape,
    pub kind: Kind,
    /// "U1.3" pad, trace id or via id.
    pub owner: String,
}

impl Copper {
    pub fn on(&self, l: Layer) -> bool {
        self.layer.map(|x| x == l).unwrap_or(true)
    }
}

/// Net of each pad, by (part, pad number).
pub fn pad_nets(c: &Circuit, n: &Netlist) -> HashMap<(String, String), String> {
    let mut m = HashMap::new();
    for net in &n.nets {
        for r in &net.pins {
            if let Some(pad) = c.pad_of(r) {
                m.insert((r.part.clone(), pad), net.name.clone());
            }
        }
    }
    m
}

/// All copper on the board: pads (with their nets), traces, vias.
pub fn copper(c: &Circuit, n: &Netlist) -> Vec<Copper> {
    let nets = pad_nets(c, n);
    let mut v = Vec::new();
    for p in &c.parts {
        for d in c.pads_world(p) {
            let net = nets
                .get(&(p.reference.clone(), d.pad.clone()))
                .cloned()
                .unwrap_or_default();
            v.push(Copper {
                net,
                layer: if d.layers.len() == 2 {
                    None
                } else {
                    Some(d.layers[0])
                },
                shape: d.shape(),
                kind: Kind::Pad,
                owner: format!(
                    "{}.{}",
                    p.reference,
                    if d.pad.is_empty() { "~" } else { &d.pad }
                ),
            });
        }
    }
    for t in &c.pcb.traces {
        for s in t.pts.windows(2) {
            v.push(Copper {
                net: t.net.clone(),
                layer: Some(t.layer),
                shape: Shape::Capsule {
                    a: s[0],
                    b: s[1],
                    r: t.w / 2.0,
                },
                kind: Kind::Track,
                owner: t.id.clone(),
            });
        }
    }
    for via in &c.pcb.vias {
        v.push(Copper {
            net: via.net.clone(),
            layer: None,
            shape: Shape::Capsule {
                a: via.at,
                b: via.at,
                r: via.d / 2.0,
            },
            kind: Kind::Via,
            owner: via.id.clone(),
        });
    }
    v
}

/// Trace width for a net by class.
pub fn width_for(c: &Circuit, n: &Netlist, net: &str) -> f64 {
    if n.net_named(net).map(|x| x.power).unwrap_or(false) {
        c.pcb.rules.power_width
    } else {
        c.pcb.rules.signal_width
    }
}

/// Unrouted connections on the board: an MST between each net's copper islands.
pub fn ratsnest(c: &Circuit, n: &Netlist) -> Vec<(String, P, P)> {
    let cu = copper(c, n);
    let mut out = Vec::new();
    for net in &n.nets {
        let items: Vec<&Copper> = cu.iter().filter(|x| x.net == net.name).collect();
        let pads: Vec<usize> = (0..items.len())
            .filter(|i| items[*i].kind == Kind::Pad)
            .collect();
        if pads.len() < 2 {
            continue;
        }
        let comp = islands(&items);
        let mut groups: std::collections::BTreeMap<usize, Vec<P>> = Default::default();
        for i in &pads {
            groups
                .entry(comp[*i])
                .or_default()
                .push(centre(&items[*i].shape));
        }
        let g: Vec<Vec<P>> = groups.into_values().collect();
        if g.len() < 2 {
            continue;
        }
        let mut done = vec![false; g.len()];
        done[0] = true;
        for _ in 1..g.len() {
            let mut best: Option<(f64, usize, P, P)> = None;
            for i in (0..g.len()).filter(|i| done[*i]) {
                for j in (0..g.len()).filter(|j| !done[*j]) {
                    for a in &g[i] {
                        for b in &g[j] {
                            let d = crate::geom::dist(*a, *b);
                            if best.map(|x| d < x.0).unwrap_or(true) {
                                best = Some((d, j, *a, *b));
                            }
                        }
                    }
                }
            }
            let (_, j, a, b) = best.unwrap();
            done[j] = true;
            out.push((net.name.clone(), a, b));
        }
    }
    out
}

pub fn centre(s: &Shape) -> P {
    match s {
        Shape::Capsule { a, b, .. } => [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0],
        Shape::Poly(p) => {
            let n = p.len() as f64;
            [
                p.iter().map(|q| q[0]).sum::<f64>() / n,
                p.iter().map(|q| q[1]).sum::<f64>() / n,
            ]
        }
    }
}

/// Connected components of same-net copper (touching on a shared layer).
pub fn islands(items: &[&Copper]) -> Vec<usize> {
    let n = items.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(p: &mut [usize], mut a: usize) -> usize {
        while p[a] != a {
            p[a] = p[p[a]];
            a = p[a];
        }
        a
    }
    let bbs: Vec<[f64; 4]> = items.iter().map(|x| x.shape.bbox()).collect();
    for i in 0..n {
        for j in i + 1..n {
            if !overlaps(bbs[i], bbs[j], 0.001) {
                continue;
            }
            let shared = [Layer::Top, Layer::Bottom]
                .iter()
                .any(|l| items[i].on(*l) && items[j].on(*l));
            if shared && items[i].shape.dist(&items[j].shape) <= 1e-6 {
                let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                parent[a.max(b)] = a.min(b);
            }
        }
    }
    (0..n).map(|i| find(&mut parent, i)).collect()
}

/// Pads of a part's pin (a pin may have several pads with one number).
pub fn pin_pads(c: &Circuit, r: &PinRef) -> Vec<P> {
    let Some(p) = c.part(&r.part) else {
        return vec![];
    };
    let Some(pad) = c.pad_of(r) else {
        return vec![];
    };
    c.pads_world(p)
        .into_iter()
        .filter(|d| d.pad == pad)
        .map(|d| d.at)
        .collect()
}

pub fn add_p(a: P, b: P) -> P {
    add(a, b)
}
