//! View models: everything a view draws, resolved to world coordinates, so
//! the frontend (and the SVG/PNG exporters) never re-implement geometry.

use crate::geom::{add, bbox_of, rot_ccw, Anchor, Prim, P};
use crate::library::{BodyStyle, PadShape};
use crate::model::{Circuit, End, Layer, Part, PinRef};
use crate::netlist::Netlist;
use crate::Origin;
use serde::Serialize;
use std::collections::HashMap;

/// A primitive with colours (None = the view's default ink).
#[derive(Debug, Clone, Serialize)]
pub struct Shape {
    #[serde(flatten)]
    pub prim: Prim,
    /// Stroke colour (serialised as `ink`: the prim already has a boolean `fill`).
    #[serde(rename = "ink", skip_serializing_if = "Option::is_none")]
    pub stroke: Option<String>,
    /// Fill colour (serialised as `paint`).
    #[serde(rename = "paint", skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
}

fn sh(prim: Prim, stroke: Option<&str>, fill: Option<&str>) -> Shape {
    Shape {
        prim,
        stroke: stroke.map(String::from),
        fill: fill.map(String::from),
    }
}

// ------------------------------------------------------------------ breadboard

#[derive(Debug, Clone, Serialize)]
pub struct HoleModel {
    pub id: String,
    pub x: f64,
    pub y: f64,
    pub group: String,
    /// Net name (or "~board/group" for an unused strip) for hover highlight.
    pub net: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BoardModel {
    pub id: String,
    pub kind: crate::breadboard::BoardKind,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub split_rails: bool,
    pub origin: Origin,
    pub holes: Vec<HoleModel>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PinModel {
    pub num: String,
    pub name: String,
    pub x: f64,
    pub y: f64,
    /// "bb1:a12" when the leg is in a hole.
    pub hole: Option<String>,
    pub net: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PartModel {
    pub reference: String,
    pub part: String,
    pub name: String,
    pub value: String,
    pub x: f64,
    pub y: f64,
    pub rot: i32,
    pub origin: Origin,
    pub edited: Option<Origin>,
    pub body: Vec<Shape>,
    pub pins: Vec<PinModel>,
    pub bounds: [f64; 4],
}

#[derive(Debug, Clone, Serialize)]
pub struct WireModel {
    pub id: String,
    pub a: P,
    pub b: P,
    pub from: String,
    pub to: String,
    pub color: String,
    pub origin: Origin,
    pub net: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RatModel {
    pub net: String,
    pub a: P,
    pub b: P,
}

#[derive(Debug, Clone, Serialize)]
pub struct BreadboardModel {
    pub boards: Vec<BoardModel>,
    pub parts: Vec<PartModel>,
    pub wires: Vec<WireModel>,
    pub ratsnest: Vec<RatModel>,
    pub bounds: [f64; 4],
}

pub fn led_color(value: &str) -> &'static str {
    let v = value.to_lowercase();
    for (k, c) in [
        ("red", "#e53935"),
        ("green", "#43a047"),
        ("yellow", "#fdd835"),
        ("blue", "#1e88e5"),
        ("white", "#f5f5f5"),
        ("orange", "#fb8c00"),
        ("pink", "#ec407a"),
        ("purple", "#8e24aa"),
    ] {
        if v.contains(k) {
            return c;
        }
    }
    "#e53935"
}

pub fn wire_hex(name: &str) -> &'static str {
    match name {
        "black" => "#1f2328",
        "red" => "#d1242f",
        "orange" => "#d97706",
        "yellow" => "#ca8a04",
        "green" => "#1a7f37",
        "teal" | "cyan" => "#0f8b8d",
        "blue" => "#0969da",
        "purple" | "violet" => "#8250df",
        "pink" => "#bf3989",
        "white" => "#e8e8e8",
        "brown" => "#8b5a2b",
        _ => "#6e7781",
    }
}

const BAND_HEX: [(&str, &str); 13] = [
    ("black", "#1a1a1a"),
    ("brown", "#7b4a1e"),
    ("red", "#d32f2f"),
    ("orange", "#f57c00"),
    ("yellow", "#fbc02d"),
    ("green", "#388e3c"),
    ("blue", "#1976d2"),
    ("violet", "#7b1fa2"),
    ("grey", "#9e9e9e"),
    ("white", "#fafafa"),
    ("gold", "#c9a227"),
    ("silver", "#b0b0b0"),
    ("tan", "#d9c19a"),
];

fn band(c: &str) -> &'static str {
    BAND_HEX
        .iter()
        .find(|x| x.0 == c)
        .map(|x| x.1)
        .unwrap_or("#999")
}

/// Breadboard body of a part in world pitches.
pub fn bb_body(c: &Circuit, p: &Part) -> Vec<Shape> {
    let Some(bb) = &p.bb else { return vec![] };
    let def = p.def();
    let tf = |q: P| add([bb.x, bb.y], rot_ccw(q, bb.rot as f64));
    let mut out = Vec::new();
    let g = &def.bb;
    let mut body = g.body;
    let legs: Vec<P> = crate::place::bb_offsets(def, bb.span)
        .into_iter()
        .filter_map(|x| x.1)
        .collect();
    if let (Some(st), Some(span)) = (&g.stretch, bb.span) {
        let d = (span - st.default) as f64 / 2.0;
        body = [body[0] + d, body[1], body[2] + d, body[3]];
    }
    let lead = "#a7a7a7";
    match g.style {
        BodyStyle::Resistor
        | BodyStyle::Diode
        | BodyStyle::CapCeramic
        | BodyStyle::Led
        | BodyStyle::CapElectrolytic
            if legs.len() == 2 =>
        {
            let mid_y = (body[1] + body[3]) / 2.0;
            let (l, r) = ([body[0], mid_y], [body[2], mid_y]);
            let (l, r) = if matches!(g.style, BodyStyle::Resistor | BodyStyle::Diode) {
                (l, r)
            } else {
                (
                    [(body[0] + body[2]) / 2.0, mid_y],
                    [(body[0] + body[2]) / 2.0, mid_y],
                )
            };
            out.push(sh(
                Prim::Line {
                    a: tf(legs[0]),
                    b: tf(l),
                    w: 0.08,
                },
                Some(lead),
                None,
            ));
            out.push(sh(
                Prim::Line {
                    a: tf(r),
                    b: tf(legs[1]),
                    w: 0.08,
                },
                Some(lead),
                None,
            ));
            match g.style {
                BodyStyle::Resistor => {
                    out.push(sh(
                        Prim::Rect {
                            a: [body[0], body[1]],
                            b: [body[2], body[3]],
                            w: 0.02,
                            fill: true,
                        }
                        .map(&tf),
                        Some("#8a7350"),
                        Some(&g.color),
                    ));
                    for (i, col) in crate::units::resistor_bands(&p.value).iter().enumerate() {
                        let x = body[0]
                            + (body[2] - body[0])
                                * (0.18 + i as f64 * if i == 3 { 0.22 } else { 0.16 });
                        out.push(sh(
                            Prim::Rect {
                                a: [x, body[1]],
                                b: [x + 0.1, body[3]],
                                w: 0.0,
                                fill: true,
                            }
                            .map(&tf),
                            None,
                            Some(band(col)),
                        ));
                    }
                }
                BodyStyle::Diode => {
                    out.push(sh(
                        Prim::Rect {
                            a: [body[0], body[1]],
                            b: [body[2], body[3]],
                            w: 0.02,
                            fill: true,
                        }
                        .map(&tf),
                        None,
                        Some(&g.color),
                    ));
                    out.push(sh(
                        Prim::Rect {
                            a: [body[0], body[1]],
                            b: [body[0] + 0.15, body[3]],
                            w: 0.0,
                            fill: true,
                        }
                        .map(&tf),
                        None,
                        Some("#dddddd"),
                    ));
                }
                BodyStyle::Led => {
                    let ctr = [(body[0] + body[2]) / 2.0, (body[1] + body[3]) / 2.0];
                    let r = (body[2] - body[0]) / 2.0;
                    out.push(sh(
                        Prim::Circle {
                            c: tf(ctr),
                            r,
                            w: 0.04,
                            fill: true,
                        },
                        Some("#00000055"),
                        Some(led_color(&p.value)),
                    ));
                    out.push(sh(
                        Prim::Circle {
                            c: tf([ctr[0] - r * 0.3, ctr[1] - r * 0.3]),
                            r: r * 0.25,
                            w: 0.0,
                            fill: true,
                        },
                        None,
                        Some("#ffffff88"),
                    ));
                }
                BodyStyle::CapElectrolytic => {
                    let ctr = [(body[0] + body[2]) / 2.0, (body[1] + body[3]) / 2.0];
                    let r = (body[2] - body[0]) / 2.0;
                    out.push(sh(
                        Prim::Circle {
                            c: tf(ctr),
                            r,
                            w: 0.04,
                            fill: true,
                        },
                        Some("#00000055"),
                        Some(&g.color),
                    ));
                    out.push(sh(
                        Prim::Text {
                            at: tf([ctr[0], ctr[1] + 0.15]),
                            s: "−".into(),
                            size: 0.5,
                            anchor: Anchor::Middle,
                        },
                        None,
                        Some("#ffffff"),
                    ));
                }
                _ => {
                    let ctr = [(body[0] + body[2]) / 2.0, (body[1] + body[3]) / 2.0];
                    out.push(sh(
                        Prim::Circle {
                            c: tf(ctr),
                            r: (body[2] - body[0]) / 2.0,
                            w: 0.03,
                            fill: true,
                        },
                        Some("#7a4f10"),
                        Some(&g.color),
                    ));
                }
            }
        }
        BodyStyle::Round => {
            let ctr = [(body[0] + body[2]) / 2.0, (body[1] + body[3]) / 2.0];
            out.push(sh(
                Prim::Circle {
                    c: tf(ctr),
                    r: (body[2] - body[0]) / 2.0,
                    w: 0.05,
                    fill: true,
                },
                Some("#000000"),
                Some(&g.color),
            ));
            if !g.label.is_empty() {
                out.push(sh(
                    Prim::Text {
                        at: tf(ctr),
                        s: g.label.clone(),
                        size: 0.8,
                        anchor: Anchor::Middle,
                    },
                    None,
                    Some("#ffffff"),
                ));
            }
        }
        _ => {
            let module = matches!(g.style, BodyStyle::Module);
            out.push(sh(
                Prim::Rect {
                    a: [body[0], body[1]],
                    b: [body[2], body[3]],
                    w: 0.05,
                    fill: true,
                }
                .map(&tf),
                Some("#00000066"),
                Some(&g.color),
            ));
            if module {
                // Header strips: a black plastic square under every pin, like real pin headers.
                for l in &legs {
                    out.push(sh(
                        Prim::Rect {
                            a: [l[0] - 0.42, l[1] - 0.42],
                            b: [l[0] + 0.42, l[1] + 0.42],
                            w: 0.0,
                            fill: true,
                        }
                        .map(&tf),
                        None,
                        Some("#1c1c1c"),
                    ));
                }
            }
            let ctr = tf([(body[0] + body[2]) / 2.0, (body[1] + body[3]) / 2.0]);
            let label = if g.label.is_empty() {
                p.reference.clone()
            } else {
                format!("{} {}", p.reference, g.label)
            };
            let size = if module { 0.9 } else { 0.5 };
            out.push(sh(
                Prim::Text {
                    at: ctr,
                    s: label,
                    size,
                    anchor: Anchor::Middle,
                },
                None,
                Some(if g.color == "#f2f0e6" {
                    "#333333"
                } else {
                    "#f5f5f5"
                }),
            ));
        }
    }
    let _ = c;
    out
}

/// Net name of every breadboard group and pin (for hover highlight).
fn bb_nets(c: &Circuit, n: &Netlist) -> (HashMap<String, String>, HashMap<PinRef, String>) {
    // Union of groups and pins via legs and wires.
    let mut parent: HashMap<String, String> = HashMap::new();
    fn find(p: &mut HashMap<String, String>, a: &str) -> String {
        let mut x = a.to_string();
        while let Some(y) = p.get(&x).cloned() {
            if y == x {
                break;
            }
            x = y;
        }
        p.insert(a.to_string(), x.clone());
        x
    }
    let union = |p: &mut HashMap<String, String>, a: &str, b: &str| {
        let (ra, rb) = (find(p, a), find(p, b));
        if ra != rb {
            p.insert(ra, rb);
        }
    };
    let group_key = |c: &Circuit, board: &str, hole: &str| -> Option<String> {
        Some(format!(
            "g:{board}/{}",
            c.board(board)?.layout().group_of(hole)?
        ))
    };
    let mut pin_nodes: Vec<(PinRef, String)> = Vec::new();
    for p in &c.parts {
        for (num, w) in c.bb_pins(p) {
            let r = PinRef::new(&p.reference, &num);
            let pk = format!("p:{r}");
            parent.entry(pk.clone()).or_insert(pk.clone());
            if let Some((b, h)) = c.hole_at(w) {
                if let Some(g) = group_key(c, &b, &h) {
                    parent.entry(g.clone()).or_insert(g.clone());
                    union(&mut parent, &pk, &g);
                }
            }
            pin_nodes.push((r, pk));
        }
    }
    for w in &c.breadboard.wires {
        let k = |e: &End| match e {
            End::Hole { board, hole } => group_key(c, board, hole),
            End::Pin(r) => Some(format!("p:{r}")),
        };
        if let (Some(a), Some(b)) = (k(&w.a), k(&w.b)) {
            parent.entry(a.clone()).or_insert(a.clone());
            parent.entry(b.clone()).or_insert(b.clone());
            union(&mut parent, &a, &b);
        }
    }
    let mut comp_net: HashMap<String, String> = HashMap::new();
    let mut pin_net: HashMap<PinRef, String> = HashMap::new();
    for (r, pk) in &pin_nodes {
        let root = find(&mut parent, pk);
        if let Some(net) = n.net_of_pin(r) {
            comp_net.entry(root).or_insert(net.name.clone());
            pin_net.insert(r.clone(), net.name.clone());
        }
    }
    let keys: Vec<String> = parent.keys().cloned().collect();
    let mut group_net = HashMap::new();
    for k in keys {
        if let Some(g) = k.strip_prefix("g:") {
            let root = find(&mut parent, &k);
            group_net.insert(
                g.to_string(),
                comp_net
                    .get(&root)
                    .cloned()
                    .unwrap_or_else(|| format!("~{root}")),
            );
        }
    }
    for (r, pk) in &pin_nodes {
        if !pin_net.contains_key(r) {
            let root = find(&mut parent, pk);
            pin_net.insert(
                r.clone(),
                comp_net
                    .get(&root)
                    .cloned()
                    .unwrap_or_else(|| format!("~{root}")),
            );
        }
    }
    (group_net, pin_net)
}

pub fn breadboard(c: &Circuit) -> BreadboardModel {
    let n = c.netlist();
    breadboard_with(c, &n)
}

pub fn breadboard_with(c: &Circuit, n: &Netlist) -> BreadboardModel {
    let (group_net, pin_net) = bb_nets(c, n);
    let boards = c
        .breadboard
        .boards
        .iter()
        .map(|b| {
            let l = b.layout();
            let (w, h) = l.size();
            let holes = l
                .holes()
                .into_iter()
                .map(|hh| {
                    let g = l.group_of(&hh.id).unwrap();
                    let key = format!("{}/{g}", b.id);
                    HoleModel {
                        net: Some(
                            group_net
                                .get(&key)
                                .cloned()
                                .unwrap_or_else(|| format!("~{key}")),
                        ),
                        id: hh.id,
                        x: b.x + hh.x,
                        y: b.y + hh.y,
                        group: g,
                    }
                })
                .collect();
            BoardModel {
                id: b.id.clone(),
                kind: b.kind,
                x: b.x,
                y: b.y,
                w,
                h,
                split_rails: b.split_rails,
                origin: b.origin.clone(),
                holes,
            }
        })
        .collect::<Vec<_>>();
    let mut parts = Vec::new();
    for p in c.parts.iter().filter(|p| p.bb.is_some()) {
        let bb = p.bb.as_ref().unwrap();
        let def = p.def();
        let pins: Vec<PinModel> = c
            .bb_pins(p)
            .into_iter()
            .map(|(num, w)| {
                let r = PinRef::new(&p.reference, &num);
                PinModel {
                    name: def.pin(&num).map(|x| x.name.clone()).unwrap_or_default(),
                    x: w[0],
                    y: w[1],
                    hole: c.hole_at(w).map(|(b, h)| format!("{b}:{h}")),
                    net: pin_net.get(&r).cloned(),
                    num,
                }
            })
            .collect();
        let body = bb_body(c, p);
        let bounds = bbox_of(
            body.iter()
                .flat_map(|s| s.prim.points())
                .chain(pins.iter().map(|q| [q.x, q.y])),
        )
        .unwrap_or([bb.x, bb.y, bb.x, bb.y]);
        parts.push(PartModel {
            reference: p.reference.clone(),
            part: p.part.clone(),
            name: def.name.clone(),
            value: p.value.clone(),
            x: bb.x,
            y: bb.y,
            rot: bb.rot,
            origin: p.origin.clone(),
            edited: p.edited.clone(),
            body,
            pins,
            bounds,
        });
    }
    let end_pos = |e: &End| -> Option<P> {
        match e {
            End::Hole { board, hole } => c.hole_pos(board, hole),
            End::Pin(r) => c
                .part(&r.part)
                .and_then(|p| c.bb_pins(p).into_iter().find(|x| x.0 == r.pin).map(|x| x.1)),
        }
    };
    let wires = c
        .breadboard
        .wires
        .iter()
        .filter_map(|w| {
            let (a, b) = (end_pos(&w.a)?, end_pos(&w.b)?);
            let net = match &w.a {
                End::Hole { board, hole } => c
                    .board(board)
                    .and_then(|bd| bd.layout().group_of(hole))
                    .and_then(|g| group_net.get(&format!("{board}/{g}")).cloned()),
                End::Pin(r) => pin_net.get(r).cloned(),
            };
            Some(WireModel {
                id: w.id.clone(),
                a,
                b,
                from: w.a.to_string(),
                to: w.b.to_string(),
                color: w.color.clone(),
                origin: w.origin.clone(),
                net,
            })
        })
        .collect::<Vec<_>>();
    let pos: HashMap<PinRef, P> = parts
        .iter()
        .flat_map(|p| {
            p.pins
                .iter()
                .map(move |q| (PinRef::new(&p.reference, &q.num), [q.x, q.y]))
        })
        .collect();
    let ratsnest = n
        .unrouted_breadboard
        .iter()
        .filter_map(|r| {
            Some(RatModel {
                net: r.net.clone(),
                a: *pos.get(&r.a)?,
                b: *pos.get(&r.b)?,
            })
        })
        .collect();
    let bounds = bbox_of(
        boards
            .iter()
            .flat_map(|b| [[b.x, b.y], [b.x + b.w, b.y + b.h]])
            .chain(
                parts
                    .iter()
                    .flat_map(|p| [[p.bounds[0], p.bounds[1]], [p.bounds[2], p.bounds[3]]]),
            ),
    )
    .map(|b| [b[0] - 1.0, b[1] - 1.0, b[2] + 1.0, b[3] + 1.0])
    .unwrap_or([0.0, 0.0, 40.0, 20.0]);
    BreadboardModel {
        boards,
        parts,
        wires,
        ratsnest,
        bounds,
    }
}

// ------------------------------------------------------------------ schematic

#[derive(Debug, Clone, Serialize)]
pub struct SymPinModel {
    pub num: String,
    pub name: String,
    pub at: P,
    pub inner: P,
    pub net: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SymbolModel {
    pub reference: String,
    pub part: String,
    pub value: String,
    pub x: f64,
    pub y: f64,
    pub rot: i32,
    pub origin: Origin,
    pub edited: Option<Origin>,
    pub body: Vec<Shape>,
    pub pins: Vec<SymPinModel>,
    pub show_pin_names: bool,
    pub bounds: [f64; 4],
}

#[derive(Debug, Clone, Serialize)]
pub struct SchWireModel {
    pub id: String,
    pub pts: Vec<P>,
    pub origin: Origin,
    pub net: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LabelModel {
    pub id: String,
    pub net: String,
    pub at: P,
    pub pin_at: P,
    pub power: bool,
    pub ground: bool,
    pub origin: Origin,
}

#[derive(Debug, Clone, Serialize)]
pub struct SchematicModel {
    pub symbols: Vec<SymbolModel>,
    pub wires: Vec<SchWireModel>,
    pub labels: Vec<LabelModel>,
    pub ratsnest: Vec<RatModel>,
    pub bounds: [f64; 4],
}

pub fn schematic(c: &Circuit) -> SchematicModel {
    let n = c.netlist();
    let mut symbols = Vec::new();
    for p in c.parts.iter().filter(|p| p.sch.is_some()) {
        let s = p.sch.as_ref().unwrap();
        let def = p.def();
        let tf = |q: P| add([s.x, s.y], rot_ccw([q[0], -q[1]], s.rot as f64));
        let mut body: Vec<Shape> = def
            .symbol
            .body
            .iter()
            .map(|b| sh(b.map(&tf), None, None))
            .collect();
        let mut pins = Vec::new();
        for pin in &def.pins {
            let Some(sp) = def.symbol.pins.iter().find(|x| x.pad == pin.pad) else {
                continue;
            };
            if pins.iter().any(|q: &SymPinModel| {
                q.num == pin.pad && def.pins.iter().filter(|x| x.pad == pin.pad).count() > 1
            }) {
                continue;
            }
            let d = (sp.dir as f64).to_radians();
            let inner = [sp.at[0] + sp.len * d.cos(), sp.at[1] + sp.len * d.sin()];
            pins.push(SymPinModel {
                num: pin.num.clone(),
                name: pin.name.clone(),
                at: tf(sp.at),
                inner: tf(inner),
                net: n
                    .net_of_pin(&PinRef::new(&p.reference, &pin.num))
                    .map(|x| x.name.clone()),
            });
        }
        let b = def.symbol.bbox;
        let top = tf([b[0], b[3]]);
        let bot = tf([b[0], b[1]]);
        body.push(sh(
            Prim::Text {
                at: [top[0].min(bot[0]), top[1].min(bot[1]) - 0.8],
                s: p.reference.clone(),
                size: 1.27,
                anchor: Anchor::Start,
            },
            None,
            None,
        ));
        body.push(sh(
            Prim::Text {
                at: [top[0].min(bot[0]), top[1].max(bot[1]) + 2.0],
                s: p.value.clone(),
                size: 1.0,
                anchor: Anchor::Start,
            },
            None,
            None,
        ));
        let bounds = bbox_of(
            body.iter()
                .flat_map(|x| x.prim.points())
                .chain(pins.iter().map(|q| q.at)),
        )
        .unwrap();
        symbols.push(SymbolModel {
            reference: p.reference.clone(),
            part: p.part.clone(),
            value: p.value.clone(),
            x: s.x,
            y: s.y,
            rot: s.rot,
            origin: s.origin.clone(),
            edited: s.edited.clone(),
            body,
            pins,
            show_pin_names: def.symbol.show_pin_names,
            bounds,
        });
    }
    let wires = c
        .schematic
        .wires
        .iter()
        .filter_map(|w| {
            let a = c.sch_pin(&w.a.part, &w.a.pin)?.0;
            let b = c.sch_pin(&w.b.part, &w.b.pin)?.0;
            let mut pts = vec![a];
            pts.extend(w.pts.iter().copied());
            pts.push(b);
            Some(SchWireModel {
                id: w.id.clone(),
                pts,
                origin: w.origin.clone(),
                net: n.net_of_pin(&w.a).map(|x| x.name.clone()),
            })
        })
        .collect();
    let labels = c
        .schematic
        .labels
        .iter()
        .filter_map(|l| {
            let pin_at = c.sch_pin(&l.pin.part, &l.pin.pin)?.0;
            Some(LabelModel {
                id: l.id.clone(),
                net: l.net.clone(),
                at: l.at,
                pin_at,
                power: l.power,
                ground: crate::netlist::voltage_of_name(&l.net) == Some(0.0),
                origin: l.origin.clone(),
            })
        })
        .collect::<Vec<_>>();
    let ratsnest = n
        .unrouted_schematic
        .iter()
        .filter_map(|r| {
            Some(RatModel {
                net: r.net.clone(),
                a: c.sch_pin(&r.a.part, &r.a.pin)?.0,
                b: c.sch_pin(&r.b.part, &r.b.pin)?.0,
            })
        })
        .collect();
    let bounds = bbox_of(
        symbols
            .iter()
            .flat_map(|s| [[s.bounds[0], s.bounds[1]], [s.bounds[2], s.bounds[3]]])
            .chain(labels.iter().map(|l| l.at)),
    )
    .map(|b| [b[0] - 10.0, b[1] - 10.0, b[2] + 10.0, b[3] + 10.0])
    .unwrap_or([0.0, 0.0, 100.0, 80.0]);
    SchematicModel {
        symbols,
        wires,
        labels,
        ratsnest,
        bounds,
    }
}

// ------------------------------------------------------------------ pcb

#[derive(Debug, Clone, Serialize)]
pub struct PadModel {
    pub pad: String,
    pub at: P,
    pub shape: PadShape,
    pub size: P,
    pub rot: f64,
    pub drill: Option<f64>,
    pub layers: Vec<Layer>,
    pub net: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FootprintModel {
    pub reference: String,
    pub value: String,
    pub kicad: String,
    pub x: f64,
    pub y: f64,
    pub rot: f64,
    pub origin: Origin,
    pub edited: Option<Origin>,
    pub pads: Vec<PadModel>,
    pub silk: Vec<Prim>,
    pub courtyard: Vec<P>,
    pub ref_at: P,
}

#[derive(Debug, Clone, Serialize)]
pub struct PcbModel {
    pub board: Option<[f64; 2]>,
    pub footprints: Vec<FootprintModel>,
    pub traces: Vec<crate::model::Trace>,
    pub vias: Vec<crate::model::Via>,
    pub ratsnest: Vec<RatModel>,
    pub rules: crate::model::Rules,
    pub bounds: [f64; 4],
}

pub fn pcb(c: &Circuit) -> PcbModel {
    let n = c.netlist();
    let nets = crate::pcb::pad_nets(c, &n);
    let mut fps = Vec::new();
    for p in c.parts.iter().filter(|p| p.pcb.is_some()) {
        let pl = p.pcb.as_ref().unwrap();
        let def = p.def();
        let tf = |q: P| add([pl.x, pl.y], rot_ccw(q, pl.rot));
        let pads = c
            .pads_world(p)
            .into_iter()
            .map(|d| PadModel {
                net: nets.get(&(p.reference.clone(), d.pad.clone())).cloned(),
                pad: d.pad,
                at: d.at,
                shape: d.shape,
                size: d.size,
                rot: d.rot,
                drill: d.drill,
                layers: d.layers,
            })
            .collect();
        let k = def.footprint.courtyard;
        fps.push(FootprintModel {
            reference: p.reference.clone(),
            value: p.value.clone(),
            kicad: def.footprint.kicad.clone(),
            x: pl.x,
            y: pl.y,
            rot: pl.rot,
            origin: pl.origin.clone(),
            edited: pl.edited.clone(),
            pads,
            silk: def.footprint.silk.iter().map(|s| s.map(&tf)).collect(),
            courtyard: c.courtyard(p).unwrap_or_default(),
            ref_at: tf([(k[0] + k[2]) / 2.0, k[1] + 1.2]),
        });
    }
    let ratsnest = crate::pcb::ratsnest(c, &n)
        .into_iter()
        .map(|(net, a, b)| RatModel { net, a, b })
        .collect();
    let bounds = match &c.pcb.board {
        Some(b) => [-2.0, -2.0, b.w + 2.0, b.h + 2.0],
        None => {
            bbox_of(fps.iter().flat_map(|f| f.courtyard.clone())).unwrap_or([0.0, 0.0, 50.0, 40.0])
        }
    };
    PcbModel {
        board: c.pcb.board.as_ref().map(|b| [b.w, b.h]),
        footprints: fps,
        traces: c.pcb.traces.clone(),
        vias: c.pcb.vias.clone(),
        ratsnest,
        rules: c.pcb.rules.clone(),
        bounds,
    }
}
