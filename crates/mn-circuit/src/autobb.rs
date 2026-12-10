//! Auto breadboard: place parts on a breadboard and add jumpers for every
//! connection of the netlist (from ops, an AI, or an imported KiCad
//! netlist), deterministically. Modules straddle the channel on the left,
//! ICs next, then three-lead parts, then two-lead parts bridging the channel.
//! Parts that do not plug in (Uno, servo, motor, heater, battery) sit beside
//! the board and are wired by their pins. Ground goes to the − rails in
//! black, supplies to the + rails in red (a second supply in orange), and
//! signals get one colour per net.

use crate::breadboard::BoardKind;
use crate::geom::{add, rot_ccw, P};
use crate::model::{BbPlace, BbWire, Board, Circuit, End, PinRef};
use crate::netlist::Netlist;
use crate::place::bb_offsets;
use crate::{OpError, Origin};
use std::collections::{BTreeMap, BTreeSet, HashSet};

const SIGNAL_COLORS: [&str; 10] = [
    "yellow", "green", "blue", "purple", "white", "brown", "grey", "pink", "teal", "cyan",
];
const OFF_BOARD: [&str; 5] = [
    "sg90-servo",
    "nema17",
    "heater-cartridge",
    "battery-18650",
    "lipo-jst",
];

pub fn run(c: &mut Circuit, board: Option<&str>, actor: &Origin) -> Result<Vec<String>, OpError> {
    let mut made = place(c, board, actor)?;
    made.extend(wire(c, actor)?);
    Ok(made)
}

fn off_board(c: &Circuit, r: &str) -> bool {
    let p = c.part(r).unwrap();
    !p.def().breadboard_friendly || OFF_BOARD.contains(&p.part.as_str())
}

/// World rectangle of a body (pitches), slightly grown.
fn body_rect(c: &Circuit, part: &str, bb: &BbPlace) -> [f64; 4] {
    let d = c.part(part).unwrap().def();
    let b = d.bb.body;
    let pts = [[b[0], b[1]], [b[2], b[1]], [b[2], b[3]], [b[0], b[3]]]
        .map(|p| add([bb.x, bb.y], rot_ccw(p, bb.rot as f64)));
    let r = crate::geom::bbox_of(pts).unwrap();
    [r[0] - 0.3, r[1] - 0.3, r[2] + 0.3, r[3] + 0.3]
}

fn inside(r: [f64; 4], p: P) -> bool {
    p[0] > r[0] && p[0] < r[2] && p[1] > r[1] && p[1] < r[3]
}

fn rect_overlap(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// Place every part that is not on a breadboard yet.
pub fn place(c: &mut Circuit, board: Option<&str>, actor: &Origin) -> Result<Vec<String>, OpError> {
    let todo: Vec<String> = c
        .parts
        .iter()
        .filter(|p| p.bb.is_none())
        .map(|p| p.reference.clone())
        .collect();
    if todo.is_empty() {
        return Ok(vec![]);
    }
    let mut made = Vec::new();
    if c.breadboard.boards.is_empty() {
        let cols: usize = todo
            .iter()
            .filter(|r| !off_board(c, r))
            .map(|r| c.part(r).unwrap().def().pins.len().div_ceil(2) + 2)
            .sum();
        let kind = match board.map(BoardKind::parse) {
            Some(Some(k)) => k,
            Some(None) => {
                return Err(OpError::new(
                    format!("unknown breadboard \"{}\"", board.unwrap()),
                    vec!["full".into(), "half".into()],
                ))
            }
            None if cols > 26 => BoardKind::Full,
            None => BoardKind::Half,
        };
        c.breadboard.boards.push(Board {
            id: "bb1".into(),
            kind,
            x: 0.0,
            y: 0.0,
            split_rails: kind == BoardKind::Full,
            origin: actor.clone(),
        });
        made.push("bb1".to_string());
    }
    // Order: modules (most pins) first, then ICs, three-lead, two-lead.
    let mut order = todo.clone();
    order.sort_by(|a, b| {
        let (pa, pb) = (
            c.part(a).unwrap().def().pins.len(),
            c.part(b).unwrap().def().pins.len(),
        );
        pb.cmp(&pa).then(crate::model::natural_cmp(a, b))
    });
    let mut offx = 0.0;
    for r in order {
        if off_board(c, &r) {
            continue;
        }
        if let Some(bb) = find_spot(c, &r) {
            let p = c.part_mut(&r).unwrap();
            p.bb = Some(bb);
            p.edited = Some(actor.clone());
        }
    }
    // Everything else beside the first board.
    let b0 = c.breadboard.boards[0].clone();
    let (bw, _) = b0.layout().size();
    let rest: Vec<String> = c
        .parts
        .iter()
        .filter(|p| p.bb.is_none())
        .map(|p| p.reference.clone())
        .collect();
    for r in rest {
        let d = c.part(&r).unwrap().def();
        let b = d.bb.body;
        let p = c.part_mut(&r).unwrap();
        p.bb = Some(BbPlace {
            x: b0.x + bw + 4.0 - b[0],
            y: b0.y + 2.0 + offx - b[1],
            rot: 0,
            span: d.bb.stretch.as_ref().map(|s| s.default),
        });
        p.edited = Some(actor.clone());
        offx += (b[3] - b[1]).max(1.0) + 3.0;
    }
    Ok(made)
}

fn find_spot(c: &Circuit, r: &str) -> Option<BbPlace> {
    let p = c.part(r).unwrap();
    let def = p.def();
    // Legs and bodies already on the board.
    let mut legs: HashSet<(i64, i64)> = HashSet::new();
    let mut used_groups: HashSet<String> = HashSet::new();
    let mut bodies: Vec<[f64; 4]> = Vec::new();
    for q in c
        .parts
        .iter()
        .filter(|q| q.bb.is_some() && q.reference != r)
    {
        for (_, w) in c.bb_pins(q) {
            legs.insert((w[0].round() as i64, w[1].round() as i64));
            if let Some((b, h)) = c.hole_at(w) {
                used_groups.insert(format!(
                    "{b}/{}",
                    c.board(&b).unwrap().layout().group_of(&h).unwrap()
                ));
            }
        }
        bodies.push(body_rect(c, &q.reference, q.bb.as_ref().unwrap()));
    }
    let stretch = def.bb.stretch.clone();
    let mut variants: Vec<(i32, Option<i32>)> = Vec::new();
    if let Some(s) = &stretch {
        variants.push((90, Some(3.clamp(s.min, s.max))));
        variants.push((0, Some(s.default)));
    } else {
        for rot in [90, 0, 270, 180] {
            variants.push((rot, None));
        }
    }
    for b in &c.breadboard.boards {
        let l = b.layout();
        let mut best: Option<(i64, i64, BbPlace)> = None;
        for (rot, span) in &variants {
            let offs: Vec<(String, P)> = bb_offsets(def, *span)
                .into_iter()
                .filter_map(|(n, o)| o.map(|o| (n, rot_ccw(o, *rot as f64))))
                .collect();
            for col in 1..=b.kind.cols() as i64 {
                for row in crate::breadboard::ROWS {
                    let y0 = l.row_y(row).unwrap();
                    let at = [b.x + col as f64, b.y + y0];
                    let place = BbPlace {
                        x: at[0],
                        y: at[1],
                        rot: *rot,
                        span: *span,
                    };
                    let mut groups: BTreeMap<String, String> = BTreeMap::new();
                    let mut fits = true;
                    for (num, o) in &offs {
                        let w = add(at, *o);
                        let Some(h) = l.hole_at(w[0] - b.x, w[1] - b.y) else {
                            fits = false;
                            break;
                        };
                        if h.starts_with(['t', 'b'])
                            && (h.starts_with("tp")
                                || h.starts_with("tn")
                                || h.starts_with("bp")
                                || h.starts_with("bn"))
                        {
                            fits = false;
                            break;
                        }
                        if legs.contains(&(w[0].round() as i64, w[1].round() as i64))
                            || bodies.iter().any(|r| inside(*r, w))
                        {
                            fits = false;
                            break;
                        }
                        let g = format!("{}/{}", b.id, l.group_of(&h).unwrap());
                        if used_groups.contains(&g) {
                            fits = false;
                            break;
                        }
                        let key = def.internal_key(def.pin(num).unwrap());
                        if let Some(k) = groups.get(&g) {
                            if *k != key {
                                fits = false;
                                break;
                            }
                        }
                        groups.insert(g, key);
                    }
                    if !fits {
                        continue;
                    }
                    let br = body_rect(c, r, &place);
                    if bodies.iter().any(|o| rect_overlap(*o, br))
                        || legs.iter().any(|(x, y)| inside(br, [*x as f64, *y as f64]))
                    {
                        continue;
                    }
                    // Leave a free column between parts so jumpers fit.
                    let cols: BTreeSet<i64> = offs
                        .iter()
                        .map(|(_, o)| (at[0] + o[0]).round() as i64)
                        .collect();
                    let crowded = cols.iter().any(|x| {
                        used_groups.iter().any(|g| {
                            g.starts_with(&format!("{}/c{}", b.id, x - 1))
                                || g.starts_with(&format!("{}/c{}", b.id, x + 1))
                        })
                    });
                    let key = (
                        if crowded { 1000 } else { 0 } + cols.iter().next().copied().unwrap_or(0),
                        (y0 * 10.0) as i64,
                    );
                    if best
                        .as_ref()
                        .map(|b| (key.0, key.1) < (b.0, b.1))
                        .unwrap_or(true)
                    {
                        best = Some((key.0, key.1, place));
                    }
                }
            }
            if best.as_ref().map(|b| b.0 < 1000).unwrap_or(false) {
                break;
            }
        }
        if let Some((_, _, p)) = best {
            return Some(p);
        }
    }
    None
}

/// Rails: (net name, polarity '+' or '-').
fn rail_plan(c: &Circuit, n: &Netlist) -> BTreeMap<String, char> {
    let mut m = BTreeMap::new();
    if !c.breadboard.boards.iter().any(|b| b.kind.has_rails()) {
        return m;
    }
    for net in n.nets.iter().filter(|x| x.is_ground()) {
        m.insert(net.name.clone(), '-');
    }
    let mut sup: Vec<&crate::netlist::Net> = n
        .nets
        .iter()
        .filter(|x| x.power && !x.is_ground())
        .collect();
    sup.sort_by(|a, b| b.pins.len().cmp(&a.pins.len()).then(a.name.cmp(&b.name)));
    for (i, net) in sup.iter().take(2).enumerate() {
        m.insert(net.name.clone(), if i == 0 { '+' } else { '*' });
    }
    m
}

struct Holes {
    taken: HashSet<String>,
}

impl Holes {
    fn new(c: &Circuit) -> Holes {
        let mut taken = HashSet::new();
        for p in &c.parts {
            for (_, w) in c.bb_pins(p) {
                if let Some((b, h)) = c.hole_at(w) {
                    taken.insert(format!("{b}:{h}"));
                }
            }
        }
        for w in &c.breadboard.wires {
            for e in [&w.a, &w.b] {
                if let End::Hole { board, hole } = e {
                    taken.insert(format!("{board}:{hole}"));
                }
            }
        }
        Holes { taken }
    }
    /// A free hole in a group, nearest to `toward`.
    fn free_in(&mut self, c: &Circuit, board: &str, group: &str, toward: P) -> Option<End> {
        let b = c.board(board)?;
        let l = b.layout();
        let mut hs: Vec<(f64, String)> = l
            .group_holes(group)
            .into_iter()
            .filter(|h| !self.taken.contains(&format!("{board}:{h}")))
            .map(|h| (crate::geom::dist(c.hole_pos(board, &h).unwrap(), toward), h))
            .collect();
        hs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap().then(a.1.cmp(&b.1)));
        let h = hs.first()?.1.clone();
        self.taken.insert(format!("{board}:{h}"));
        Some(End::Hole {
            board: board.into(),
            hole: h,
        })
    }
}

/// The group a pin sits in, if it is in a hole.
fn pin_group(c: &Circuit, r: &PinRef) -> Option<(String, String, P)> {
    let p = c.part(&r.part)?;
    let w = c.bb_pins(p).into_iter().find(|(n, _)| *n == r.pin)?.1;
    let (b, h) = c.hole_at(w)?;
    let g = c.board(&b)?.layout().group_of(&h)?;
    Some((b, g, w))
}

fn pin_pos(c: &Circuit, r: &PinRef) -> Option<P> {
    let p = c.part(&r.part)?;
    c.bb_pins(p)
        .into_iter()
        .find(|(n, _)| *n == r.pin)
        .map(|x| x.1)
}

/// An end for a wire leaving `r` toward `toward`.
fn access(c: &Circuit, holes: &mut Holes, r: &PinRef, toward: P) -> End {
    if let Some((b, g, _)) = pin_group(c, r) {
        if let Some(e) = holes.free_in(c, &b, &g, toward) {
            return e;
        }
    }
    End::Pin(r.clone())
}

/// Add jumpers until the breadboard shows every connection.
pub fn wire(c: &mut Circuit, actor: &Origin) -> Result<Vec<String>, OpError> {
    let mut made = Vec::new();
    let n = c.netlist();
    let rails = rail_plan(c, &n);
    let mut holes = Holes::new(c);
    let signal_color: BTreeMap<String, &str> = n
        .nets
        .iter()
        .filter(|x| !x.power)
        .enumerate()
        .map(|(i, x)| (x.name.clone(), SIGNAL_COLORS[i % SIGNAL_COLORS.len()]))
        .collect();
    let color_of = |net: &str| -> String {
        match rails.get(net) {
            Some('-') => "black".into(),
            Some('+') => "red".into(),
            Some(_) => "orange".into(),
            None => {
                if n.net_named(net).map(|x| x.is_ground()).unwrap_or(false) {
                    "black".into()
                } else if n.net_named(net).map(|x| x.power).unwrap_or(false) {
                    "red".into()
                } else {
                    signal_color.get(net).copied().unwrap_or("yellow").into()
                }
            }
        }
    };
    let add_wire = |c: &mut Circuit, a: End, b: End, col: String, made: &mut Vec<String>| {
        let id = Circuit::next_id("w", c.breadboard.wires.iter().map(|w| w.id.as_str()));
        c.breadboard.wires.push(BbWire {
            id: id.clone(),
            a,
            b,
            color: col,
            origin: actor.clone(),
            edited: None,
        });
        made.push(id);
    };
    // Power nets to their rails.
    let pending: BTreeSet<String> = n
        .unrouted_breadboard
        .iter()
        .map(|r| r.net.clone())
        .collect();
    for (net_name, pol) in &rails {
        if !pending.contains(net_name) {
            continue;
        }
        let net = n.net_named(net_name).unwrap();
        let rows: (&str, &str) = match pol {
            '-' => ("tn", "bn"),
            '+' => (
                "tp",
                if rails.values().any(|p| *p == '*') {
                    "tp"
                } else {
                    "bp"
                },
            ),
            _ => ("bp", "bp"),
        };
        let mut done: HashSet<String> = HashSet::new();
        let mut used_rails: BTreeSet<(String, String)> = BTreeSet::new();
        for r in &net.pins {
            let p = c.part(&r.part).unwrap();
            let key = format!(
                "{}/{}",
                r.part,
                p.def().internal_key(p.def().pin(&r.pin).unwrap())
            );
            if done.contains(&key) {
                continue;
            }
            let (board, from, at) = match pin_group(c, r) {
                Some((b, g, w)) => {
                    if !done.insert(format!("g:{b}/{g}")) {
                        done.insert(key);
                        continue;
                    }
                    (b, Some(g), w)
                }
                None => (
                    c.breadboard.boards[0].id.clone(),
                    None,
                    pin_pos(c, r).unwrap_or([0.0, 0.0]),
                ),
            };
            done.insert(key);
            let b = c.board(&board).unwrap().clone();
            if !b.kind.has_rails() {
                continue;
            }
            let l = b.layout();
            let top = match &from {
                Some(g) => g.ends_with('t'),
                None => at[1] < b.y + 9.5,
            };
            let row = if top { rows.0 } else { rows.1 };
            // Nearest free rail hole.
            let mut cands: Vec<(f64, String)> = l
                .rail_cols()
                .into_iter()
                .map(|col| format!("{row}{col}"))
                .filter(|h| !holes.taken.contains(&format!("{board}:{h}")))
                .map(|h| (crate::geom::dist(c.hole_pos(&board, &h).unwrap(), at), h))
                .collect();
            cands.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap().then(a.1.cmp(&b.1)));
            let Some((_, rh)) = cands.first().cloned() else {
                continue;
            };
            let rail_pos = c.hole_pos(&board, &rh).unwrap();
            let start = match &from {
                Some(g) => holes
                    .free_in(c, &board, g, rail_pos)
                    .unwrap_or(End::Pin(r.clone())),
                None => End::Pin(r.clone()),
            };
            holes.taken.insert(format!("{board}:{rh}"));
            used_rails.insert((board.clone(), l.group_of(&rh).unwrap()));
            add_wire(
                c,
                start,
                End::Hole {
                    board: board.clone(),
                    hole: rh,
                },
                color_of(net_name),
                &mut made,
            );
        }
        // Join the rail pieces used (top/bottom, left/right halves).
        let pieces: Vec<(String, String)> = used_rails.into_iter().collect();
        for w in pieces.windows(2) {
            let (b, g1) = &w[0];
            let (b2, g2) = &w[1];
            if b != b2 {
                continue;
            }
            let l = c.board(b).unwrap().layout();
            let pick = |holes: &Holes, g: &str| -> Option<String> {
                l.group_holes(g)
                    .into_iter()
                    .find(|h| !holes.taken.contains(&format!("{b}:{h}")))
            };
            // Bridge a split rail across the middle; join top and bottom at the left end.
            let (h1, h2) = if g1.ends_with('L') && g2.ends_with('R') && g1[..2] == g2[..2] {
                (
                    l.group_holes(g1)
                        .into_iter()
                        .rev()
                        .find(|h| !holes.taken.contains(&format!("{b}:{h}"))),
                    pick(&holes, g2),
                )
            } else {
                (pick(&holes, g1), pick(&holes, g2))
            };
            if let (Some(a), Some(z)) = (h1, h2) {
                holes.taken.insert(format!("{b}:{a}"));
                holes.taken.insert(format!("{b}:{z}"));
                add_wire(
                    c,
                    End::Hole {
                        board: b.clone(),
                        hole: a,
                    },
                    End::Hole {
                        board: b.clone(),
                        hole: z,
                    },
                    color_of(net_name),
                    &mut made,
                );
            }
        }
    }
    // Whatever is still open: a jumper per ratsnest line.
    for _ in 0..4 {
        let n = c.netlist();
        if n.unrouted_breadboard.is_empty() {
            break;
        }
        for rs in &n.unrouted_breadboard {
            let pa = pin_pos(c, &rs.a).unwrap_or([0.0, 0.0]);
            let pb = pin_pos(c, &rs.b).unwrap_or([0.0, 0.0]);
            let a = access(c, &mut holes, &rs.a, pb);
            let b = access(c, &mut holes, &rs.b, pa);
            if a != b {
                add_wire(c, a, b, color_of(&rs.net), &mut made);
            }
        }
    }
    Ok(made)
}
