//! Schematic generation: a deterministic layered layout grouped by function
//! (power on the left, microcontrollers in the middle, passives next to
//! them, peripherals on the right), and wires/labels/power symbols for every
//! connection the schematic does not show yet.

use crate::geom::{snap, P};
use crate::library::Category;
use crate::model::{natural_cmp, Circuit, PinRef, SchLabel, SchPlace, SchWire};
use crate::netlist::Netlist;
use crate::Origin;
use std::collections::{BTreeMap, BTreeSet};

const GRID: f64 = 2.54;

/// Column of a part by function: 0 power, 1 MCU, 2 passives, 3 peripherals.
fn column(c: &Circuit, r: &str) -> usize {
    let p = c.part(r).unwrap();
    let d = p.def();
    if d.mcu {
        return 1;
    }
    match d.category {
        Category::Power => 0,
        Category::Connector if d.pins.len() <= 3 => 0,
        Category::Passive | Category::Discrete | Category::Indicator | Category::Switch => 2,
        _ => 3,
    }
}

/// Symbol extent (y down) for a rotation-0 symbol.
fn extent(c: &Circuit, r: &str) -> [f64; 4] {
    let b = c.part(r).unwrap().def().symbol.bbox;
    [b[0] - 2.54, -b[3] - 2.54, b[2] + 2.54, -b[1] + 2.54]
}

/// Lay out every symbol (or only those without a position).
pub fn autoplace(c: &mut Circuit, only_missing: bool, actor: &Origin) {
    let n = c.netlist();
    let refs: Vec<String> = c
        .parts
        .iter()
        .filter(|p| !only_missing || p.sch.is_none())
        .map(|p| p.reference.clone())
        .collect();
    if refs.is_empty() {
        return;
    }
    if only_missing && c.parts.iter().any(|p| p.sch.is_some()) {
        // Append below everything, in its column.
        for r in refs {
            let col = column(c, &r);
            let x = 40.0 + col as f64 * 60.0;
            let bottom = c
                .parts
                .iter()
                .filter_map(|p| p.sch.as_ref().map(|s| (p, s)))
                .map(|(p, s)| s.y + extent(c, &p.reference)[3])
                .fold(30.0_f64, f64::max);
            let e = extent(c, &r);
            let y = snap(bottom - e[1] + 5.08, GRID);
            c.part_mut(&r).unwrap().sch = Some(SchPlace {
                x: snap(x, GRID),
                y,
                rot: 0,
                origin: actor.clone(),
                edited: None,
            });
        }
        return;
    }
    let mut cols: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for r in &refs {
        cols.entry(column(c, r)).or_default().push(r.clone());
    }
    // Passives sit next to the part they connect to: order by their anchor.
    let anchor_of = |r: &str| -> String {
        let mut best = String::new();
        for net in n
            .nets
            .iter()
            .filter(|x| !x.power && x.pins.iter().any(|p| p.part == r))
        {
            for p in &net.pins {
                if p.part != r
                    && column(c, &p.part) != 2
                    && (best.is_empty() || natural_cmp(&p.part, &best).is_lt())
                {
                    best = p.part.clone();
                }
            }
        }
        best
    };
    let anchors: BTreeMap<String, String> =
        refs.iter().map(|r| (r.clone(), anchor_of(r))).collect();
    let mut x = 30.0;
    for (col, mut rs) in cols {
        if col == 2 {
            rs.sort_by(|a, b| anchors[a].cmp(&anchors[b]).then(natural_cmp(a, b)));
        } else {
            rs.sort_by(|a, b| natural_cmp(a, b));
        }
        let width = rs
            .iter()
            .map(|r| {
                let e = extent(c, r);
                e[2] - e[0]
            })
            .fold(0.0, f64::max);
        let mut y = 30.0;
        for r in rs {
            let e = extent(c, &r);
            let sx = snap(x - e[0] + (width - (e[2] - e[0])) / 2.0, GRID);
            let sy = snap(y - e[1], GRID);
            let p = c.part_mut(&r).unwrap();
            match &mut p.sch {
                Some(s) => {
                    s.x = sx;
                    s.y = sy;
                    s.rot = 0;
                    if s.origin != *actor {
                        s.edited = Some(actor.clone());
                    }
                }
                None => {
                    p.sch = Some(SchPlace {
                        x: sx,
                        y: sy,
                        rot: 0,
                        origin: actor.clone(),
                        edited: None,
                    })
                }
            }
            y = sy + e[3] + 7.62;
        }
        x += width + 20.32;
    }
}

/// Draw every connection the schematic is missing: short two-pin nets as
/// wires, power nets as power symbols, everything else as net labels.
pub fn autoroute(c: &mut Circuit, actor: &Origin) -> Vec<String> {
    autoplace(c, true, actor);
    let n: Netlist = c.netlist();
    let mut created = Vec::new();
    let pending: BTreeSet<String> = n.unrouted_schematic.iter().map(|r| r.net.clone()).collect();
    for net in n.nets.iter().filter(|x| pending.contains(&x.name)) {
        let pts: Vec<(PinRef, P, P)> = net
            .pins
            .iter()
            .filter_map(|r| c.sch_pin(&r.part, &r.pin).map(|(a, d)| (r.clone(), a, d)))
            .collect();
        // Two pins close together: one wire.
        if !net.power
            && pts.len() == 2
            && crate::geom::dist(pts[0].1, pts[1].1) < 25.0
            && pts[0].0.part != pts[1].0.part
        {
            let id = Circuit::next_id("sw", c.schematic.wires.iter().map(|w| w.id.as_str()));
            let (a, b) = (pts[0].1, pts[1].1);
            let mid = if (a[0] - b[0]).abs() < 1e-6 || (a[1] - b[1]).abs() < 1e-6 {
                vec![]
            } else {
                vec![[b[0], a[1]]]
            };
            c.schematic.wires.push(SchWire {
                id: id.clone(),
                a: pts[0].0.clone(),
                b: pts[1].0.clone(),
                pts: mid,
                origin: actor.clone(),
            });
            created.push(id);
            continue;
        }
        // One label per pin (pins of one part joined internally need only one).
        let mut done_keys: BTreeSet<(String, String)> = BTreeSet::new();
        for (r, at, dir) in &pts {
            let p = c.part(&r.part).unwrap();
            let key = (
                r.part.clone(),
                p.def().internal_key(p.def().pin(&r.pin).unwrap()),
            );
            if !done_keys.insert(key) {
                continue;
            }
            if c.schematic
                .labels
                .iter()
                .any(|l| l.pin == *r && l.net == net.name)
            {
                continue;
            }
            let len = if net.power { 5.08 } else { 2.54 };
            let id = Circuit::next_id("l", c.schematic.labels.iter().map(|l| l.id.as_str()));
            c.schematic.labels.push(SchLabel {
                id: id.clone(),
                net: net.name.clone(),
                pin: r.clone(),
                at: [
                    crate::geom::r3(at[0] + dir[0] * len),
                    crate::geom::r3(at[1] + dir[1] * len),
                ],
                power: net.power,
                origin: actor.clone(),
            });
            created.push(id);
        }
    }
    created
}

/// Label position for a pin (a stub away from the symbol).
pub fn label_at(c: &Circuit, pin: &PinRef, power: bool) -> Option<P> {
    let (at, dir) = c.sch_pin(&pin.part, &pin.pin)?;
    let len = if power { 5.08 } else { 2.54 };
    Some([
        crate::geom::r3(at[0] + dir[0] * len),
        crate::geom::r3(at[1] + dir[1] * len),
    ])
}
