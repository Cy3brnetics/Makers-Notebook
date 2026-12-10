//! Design rule checks with exact geometry: copper clearance and shorts,
//! unrouted connections, overlapping courtyards, board edge clearance,
//! footprints off the board, minimum width/drill/annular ring, acute
//! angles (acid traps, warning), and isolated copper (tracks/vias that reach
//! no pad of their net, warning).

use crate::geom::{dist, Shape};
use crate::model::{Circuit, Layer};
use crate::pcb::{copper, islands, ratsnest, Copper, Kind};
use crate::{Issue, Severity};
use std::collections::BTreeMap;

fn overlap_bb(a: [f64; 4], b: [f64; 4], m: f64) -> bool {
    a[0] < b[2] + m && b[0] < a[2] + m && a[1] < b[3] + m && b[1] < a[3] + m
}

pub fn check(c: &Circuit) -> Vec<Issue> {
    let mut out = Vec::new();
    let Some(board) = &c.pcb.board else {
        if c.parts.iter().any(|p| p.pcb.is_some()) {
            out.push(Issue::new(
                "no_outline",
                Severity::Error,
                "the board has no outline: set a board size".into(),
            ));
        }
        return out;
    };
    let r = &c.pcb.rules;
    let n = c.netlist();
    let cu: Vec<Copper> = copper(c, &n);
    let eps = 1e-4;

    // Clearance and shorts between different nets.
    let bbs: Vec<[f64; 4]> = cu.iter().map(|x| x.shape.bbox()).collect();
    let mut seen: BTreeMap<(String, String), ()> = BTreeMap::new();
    for i in 0..cu.len() {
        for j in i + 1..cu.len() {
            let (a, b) = (&cu[i], &cu[j]);
            if !a.net.is_empty() && a.net == b.net {
                continue;
            }
            if a.kind == Kind::Pad
                && b.kind == Kind::Pad
                && a.owner.split('.').next() == b.owner.split('.').next()
                && a.net == b.net
            {
                continue;
            }
            if !overlap_bb(bbs[i], bbs[j], r.clearance) {
                continue;
            }
            let shared = [Layer::Top, Layer::Bottom]
                .iter()
                .any(|l| a.on(*l) && b.on(*l));
            if !shared {
                continue;
            }
            // Pads of one footprint sit where the footprint puts them.
            if a.kind == Kind::Pad
                && b.kind == Kind::Pad
                && a.owner.split('.').next() == b.owner.split('.').next()
            {
                continue;
            }
            let d = a.shape.dist(&b.shape);
            if d + eps < r.clearance {
                let key = (
                    a.owner.clone().min(b.owner.clone()),
                    a.owner.clone().max(b.owner.clone()),
                );
                if seen.insert(key, ()).is_some() {
                    continue;
                }
                let pos = crate::pcb::centre(&a.shape);
                let (code, sev, what) = if d <= eps {
                    (
                        "clearance",
                        Severity::Error,
                        "touches (short circuit)".to_string(),
                    )
                } else {
                    ("clearance", Severity::Error, format!("is {:.3} mm from", d))
                };
                let nets: Vec<String> = [a.net.clone(), b.net.clone()]
                    .into_iter()
                    .filter(|x| !x.is_empty())
                    .collect();
                out.push(
                    Issue::new(
                        code,
                        sev,
                        format!(
                            "{} ({}) {what} {} ({}); minimum {} mm",
                            a.owner,
                            if a.net.is_empty() { "no net" } else { &a.net },
                            b.owner,
                            if b.net.is_empty() { "no net" } else { &b.net },
                            r.clearance
                        ),
                    )
                    .at([a.owner.clone(), b.owner.clone()])
                    .nets(nets)
                    .pos(pos),
                );
            }
        }
    }

    // Unrouted connections, one issue per net.
    let mut un: BTreeMap<String, Vec<(crate::geom::P, crate::geom::P)>> = BTreeMap::new();
    for (net, a, b) in ratsnest(c, &n) {
        un.entry(net).or_default().push((a, b));
    }
    for (net, pairs) in un {
        out.push(
            Issue::new(
                "unrouted",
                Severity::Error,
                format!(
                    "net {net}: {} connection{} not routed",
                    pairs.len(),
                    if pairs.len() == 1 { "" } else { "s" }
                ),
            )
            .nets([net])
            .pos(pairs[0].0),
        );
    }

    // Courtyards.
    let placed: Vec<(&str, Vec<crate::geom::P>)> = c
        .parts
        .iter()
        .filter_map(|p| c.courtyard(p).map(|k| (p.reference.as_str(), k)))
        .collect();
    for i in 0..placed.len() {
        for j in i + 1..placed.len() {
            if Shape::Poly(placed[i].1.clone()).dist(&Shape::Poly(placed[j].1.clone())) <= 0.0 {
                let pos = placed[i].1[0];
                out.push(
                    Issue::new(
                        "courtyard_overlap",
                        Severity::Error,
                        format!("{} and {} overlap", placed[i].0, placed[j].0),
                    )
                    .at([placed[i].0.to_string(), placed[j].0.to_string()])
                    .pos(pos),
                );
            }
        }
        let inside = placed[i].1.iter().all(|p| {
            p[0] >= -eps && p[1] >= -eps && p[0] <= board.w + eps && p[1] <= board.h + eps
        });
        if !inside {
            out.push(
                Issue::new(
                    "off_board",
                    Severity::Error,
                    format!("{} is not inside the board outline", placed[i].0),
                )
                .at([placed[i].0.to_string()])
                .pos(placed[i].1[0]),
            );
        }
    }

    // Board edge.
    let edge = [
        Shape::Capsule {
            a: [0.0, 0.0],
            b: [board.w, 0.0],
            r: 0.0,
        },
        Shape::Capsule {
            a: [board.w, 0.0],
            b: [board.w, board.h],
            r: 0.0,
        },
        Shape::Capsule {
            a: [board.w, board.h],
            b: [0.0, board.h],
            r: 0.0,
        },
        Shape::Capsule {
            a: [0.0, board.h],
            b: [0.0, 0.0],
            r: 0.0,
        },
    ];
    let mut edge_seen: BTreeMap<String, ()> = BTreeMap::new();
    for x in &cu {
        let d = edge
            .iter()
            .map(|e| e.dist(&x.shape))
            .fold(f64::INFINITY, f64::min);
        let ctr = crate::pcb::centre(&x.shape);
        let outside = ctr[0] < 0.0 || ctr[1] < 0.0 || ctr[0] > board.w || ctr[1] > board.h;
        if (d + eps < r.edge_clearance || outside)
            && edge_seen.insert(x.owner.clone(), ()).is_none()
        {
            out.push(
                Issue::new(
                    "edge_clearance",
                    Severity::Error,
                    format!(
                        "{} is {:.2} mm from the board edge (minimum {} mm)",
                        x.owner,
                        if outside { 0.0 } else { d },
                        r.edge_clearance
                    ),
                )
                .at([x.owner.clone()])
                .pos(ctr),
            );
        }
    }

    // Manufacturing minimums.
    for t in &c.pcb.traces {
        if t.w + eps < r.min_width {
            out.push(
                Issue::new(
                    "track_width",
                    Severity::Error,
                    format!(
                        "trace {} is {} mm wide (minimum {})",
                        t.id, t.w, r.min_width
                    ),
                )
                .at([t.id.clone()])
                .pos(t.pts[0]),
            );
        }
    }
    for v in &c.pcb.vias {
        if v.drill + eps < r.min_drill {
            out.push(
                Issue::new(
                    "drill",
                    Severity::Error,
                    format!("via {} drill {} mm is below {}", v.id, v.drill, r.min_drill),
                )
                .at([v.id.clone()])
                .pos(v.at),
            );
        }
        if (v.d - v.drill) / 2.0 + eps < r.min_annular {
            out.push(
                Issue::new(
                    "annular_ring",
                    Severity::Error,
                    format!("via {} annular ring is below {} mm", v.id, r.min_annular),
                )
                .at([v.id.clone()])
                .pos(v.at),
            );
        }
    }

    // Acid traps: two segments of one net meeting at less than 90°.
    let mut ends: BTreeMap<(i64, i64, Layer, String), Vec<crate::geom::P>> = BTreeMap::new();
    for t in &c.pcb.traces {
        for w in t.pts.windows(2) {
            for (p, q) in [(w[0], w[1]), (w[1], w[0])] {
                ends.entry((
                    (p[0] * 1000.0).round() as i64,
                    (p[1] * 1000.0).round() as i64,
                    t.layer,
                    t.net.clone(),
                ))
                .or_default()
                .push(q);
            }
        }
    }
    for ((x, y, _, net), qs) in ends {
        let p = [x as f64 / 1000.0, y as f64 / 1000.0];
        if qs.len() < 2
            || cu
                .iter()
                .any(|k| k.kind == Kind::Pad && k.shape.point_dist(p) <= 0.0)
        {
            continue;
        }
        for i in 0..qs.len() {
            for j in i + 1..qs.len() {
                let (a, b) = (
                    [qs[i][0] - p[0], qs[i][1] - p[1]],
                    [qs[j][0] - p[0], qs[j][1] - p[1]],
                );
                let cos = (a[0] * b[0] + a[1] * b[1])
                    / (dist([0.0, 0.0], a) * dist([0.0, 0.0], b)).max(1e-12);
                if cos > 1e-6 {
                    out.push(
                        Issue::new(
                            "acid_trap",
                            Severity::Warning,
                            format!(
                                "net {net}: traces meet at an acute angle at ({:.2}, {:.2})",
                                p[0], p[1]
                            ),
                        )
                        .nets([net.clone()])
                        .pos(p),
                    );
                }
            }
        }
    }
    // Isolated copper: tracks/vias of a net that touch none of its pads
    // (stubs left after deleting a part, or a hand trace drawn short).
    let mut by_net: BTreeMap<&str, Vec<&Copper>> = BTreeMap::new();
    for k in cu.iter().filter(|k| !k.net.is_empty()) {
        by_net.entry(k.net.as_str()).or_default().push(k);
    }
    for (net, items) in by_net {
        let comp = islands(&items);
        let mut groups: BTreeMap<usize, Vec<&Copper>> = BTreeMap::new();
        for (i, k) in items.iter().enumerate() {
            groups.entry(comp[i]).or_default().push(k);
        }
        for g in groups.values() {
            if g.iter().any(|k| k.kind == Kind::Pad) {
                continue;
            }
            let mut owners: Vec<String> = g.iter().map(|k| k.owner.clone()).collect();
            owners.dedup();
            out.push(
                Issue::new(
                    "isolated_copper",
                    Severity::Warning,
                    format!(
                        "net {net}: {} reach{} no pad (isolated copper)",
                        owners.join(", "),
                        if owners.len() == 1 { "es" } else { "" }
                    ),
                )
                .at(owners)
                .nets([net.to_string()])
                .pos(crate::pcb::centre(&g[0].shape)),
            );
        }
    }
    out.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then(a.code.cmp(&b.code))
            .then(a.message.cmp(&b.message))
    });
    out
}
