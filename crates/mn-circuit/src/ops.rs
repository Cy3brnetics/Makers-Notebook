//! Typed ops for people and models. `apply(op, actor)` stamps the actor's
//! [`Origin`] on what it creates; ops have no origin field and unknown
//! fields are rejected, so a model cannot claim to be the user. Mistakes come
//! back with the nearest valid names.

use crate::breadboard::BoardKind;
use crate::geom::P;
use crate::library::{library, nearest};
use crate::model::*;
use crate::netlist::is_power_name;
use crate::units::normalise;
use crate::{OpError, Origin, View};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// A position: a hole ("bb1:a12", or "a12" with one breadboard) or coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Loc {
    Hole(String),
    Xy([f64; 2]),
}

fn bb_view() -> View {
    View::Breadboard
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Op {
    AddBreadboard {
        kind: String,
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        at: Option<[f64; 2]>,
        #[serde(default)]
        split_rails: Option<bool>,
    },
    PlacePart {
        part: String,
        #[serde(default, rename = "ref")]
        reference: Option<String>,
        #[serde(default)]
        value: Option<String>,
        #[serde(default)]
        at: Option<Loc>,
        #[serde(default)]
        rot: Option<i32>,
        #[serde(default)]
        span: Option<i32>,
    },
    Move {
        #[serde(rename = "ref")]
        reference: String,
        #[serde(default = "bb_view")]
        view: View,
        to: Loc,
        #[serde(default)]
        rot: Option<f64>,
        #[serde(default)]
        span: Option<i32>,
    },
    Rotate {
        #[serde(rename = "ref")]
        reference: String,
        #[serde(default = "bb_view")]
        view: View,
        #[serde(default)]
        deg: Option<f64>,
    },
    Delete {
        id: String,
    },
    Connect {
        a: String,
        b: String,
    },
    Disconnect {
        a: String,
        b: String,
    },
    AddWire {
        #[serde(default = "bb_view")]
        view: View,
        from: String,
        to: String,
        #[serde(default)]
        color: Option<String>,
    },
    SetWireColor {
        id: String,
        color: String,
    },
    SetValue {
        #[serde(rename = "ref")]
        reference: String,
        value: String,
    },
    SetLabel {
        pin: String,
        name: String,
    },
    SetBoardSize {
        #[serde(default)]
        w: Option<f64>,
        #[serde(default)]
        h: Option<f64>,
        #[serde(default)]
        auto: Option<bool>,
    },
    SetRule {
        name: String,
        value: f64,
    },
    Autoplace {
        view: View,
    },
    Autoroute {
        view: View,
        #[serde(default)]
        passes: Option<u32>,
    },
    AutoBreadboard {
        #[serde(default)]
        board: Option<String>,
    },
    ConvertToPcb {
        #[serde(default)]
        w: Option<f64>,
        #[serde(default)]
        h: Option<f64>,
    },
    AddTrace {
        layer: Layer,
        points: Vec<[f64; 2]>,
        #[serde(default)]
        net: Option<String>,
        #[serde(default)]
        width: Option<f64>,
    },
    AddVia {
        at: [f64; 2],
        #[serde(default)]
        net: Option<String>,
    },
    AddPour {
        net: String,
        #[serde(default = "bottom")]
        layer: Layer,
    },
    RunErc {},
    RunDrc {},
}

fn bottom() -> Layer {
    Layer::Bottom
}

pub const OP_NAMES: [&str; 22] = [
    "add_breadboard",
    "place_part",
    "move",
    "rotate",
    "delete",
    "connect",
    "disconnect",
    "add_wire",
    "set_wire_color",
    "set_value",
    "set_label",
    "set_board_size",
    "set_rule",
    "autoplace",
    "autoroute",
    "auto_breadboard",
    "convert_to_pcb",
    "add_trace",
    "add_via",
    "add_pour",
    "run_erc",
    "run_drc",
];

/// Wire colours (the Markdown ```wiring palette).
pub const WIRE_COLORS: [&str; 15] = [
    "black", "red", "orange", "yellow", "green", "teal", "blue", "purple", "pink", "gray", "white",
    "brown", "grey", "violet", "cyan",
];

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct OpResult {
    /// Ids of what was created (refs, wire ids, trace ids…).
    pub created: Vec<String>,
    pub message: String,
    /// ERC/DRC issues or the route report, for ops that produce one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OpFailure {
    pub index: usize,
    pub error: OpError,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ApplyReport {
    pub applied: usize,
    pub errors: Vec<OpFailure>,
    pub created: Vec<String>,
    pub results: Vec<OpResult>,
    pub rev: u64,
}

/// Parse a JSON op, turning serde errors into helpful ones.
pub fn parse_op(v: Value) -> Result<Op, OpError> {
    let name = v
        .get("op")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    if name.is_empty() {
        return Err(OpError::new(
            "an op needs an \"op\" field",
            OP_NAMES.iter().take(6).map(|s| s.to_string()).collect(),
        ));
    }
    if !OP_NAMES.contains(&name.as_str()) {
        return Err(OpError::new(
            format!("unknown op \"{name}\""),
            nearest(&name, OP_NAMES.iter().copied()),
        ));
    }
    serde_json::from_value::<Op>(v).map_err(|e| {
        let m = e.to_string();
        let m = m.replace(" at line 1 column", "").replace('`', "\"");
        OpError::msg(format!("{name}: {m}"))
    })
}

fn sugg_list<'a>(word: &str, c: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    nearest(word, c)
}

/// "U1.GPIO2" → the pin, with suggestions.
pub fn resolve_pin(c: &Circuit, s: &str) -> Result<PinRef, OpError> {
    let Some((part, pin)) = s.split_once('.') else {
        return Err(OpError::msg(format!(
            "\"{s}\" is not REF.PIN (e.g. U1.GPIO2 or R1.1)"
        )));
    };
    let part = part.trim();
    let Some(p) = c.part(part) else {
        return Err(OpError::new(
            format!("no part \"{part}\""),
            sugg_list(part, c.parts.iter().map(|p| p.reference.as_str())),
        ));
    };
    let def = p.def();
    match def.find_pin(pin) {
        Some(x) => Ok(PinRef::new(part, &x.num)),
        None => {
            let names = def.pin_names();
            let s = sugg_list(pin, names.iter().map(|s| s.as_str()))
                .into_iter()
                .map(|n| format!("{part}.{n}"))
                .collect();
            Err(OpError::new(
                format!("{part} ({}) has no pin \"{pin}\"", def.name),
                s,
            ))
        }
    }
}

fn resolve_hole(c: &Circuit, s: &str) -> Result<(String, String, P), OpError> {
    let (board, hole) = match s.split_once(':') {
        Some((b, h)) => (b.trim().to_string(), h.trim().to_ascii_lowercase()),
        None if c.breadboard.boards.len() == 1 => (
            c.breadboard.boards[0].id.clone(),
            s.trim().to_ascii_lowercase(),
        ),
        None => {
            return Err(OpError::new(
                format!("\"{s}\": say which breadboard, e.g. bb1:{s}"),
                c.breadboard
                    .boards
                    .iter()
                    .map(|b| format!("{}:{s}", b.id))
                    .collect(),
            ))
        }
    };
    let Some(b) = c.board(&board) else {
        return Err(OpError::new(
            format!("no breadboard \"{board}\""),
            c.breadboard.boards.iter().map(|b| b.id.clone()).collect(),
        ));
    };
    let l = b.layout();
    let Some((x, y)) = l.hole_pos(&hole) else {
        return Err(OpError::msg(format!(
            "{board} ({:?}) has no hole \"{hole}\": rows a–j and columns 1–{}; rails tp/tn/bp/bn",
            b.kind,
            b.kind.cols()
        )));
    };
    Ok((board, hole, [b.x + x, b.y + y]))
}

fn loc_bb(c: &Circuit, l: &Loc) -> Result<P, OpError> {
    match l {
        Loc::Hole(s) => resolve_hole(c, s).map(|x| x.2),
        Loc::Xy(p) => Ok(*p),
    }
}

fn loc_xy(l: &Loc, what: &str) -> Result<P, OpError> {
    match l {
        Loc::Xy(p) => Ok(*p),
        Loc::Hole(s) => Err(OpError::msg(format!(
            "{what} positions are [x, y] in mm, not \"{s}\""
        ))),
    }
}

fn norm_rot(r: i32) -> Result<i32, OpError> {
    let r = r.rem_euclid(360);
    if r % 90 != 0 {
        return Err(OpError::msg(format!(
            "breadboard rotation must be 0, 90, 180 or 270, not {r}"
        )));
    }
    Ok(r)
}

fn mark_edit(o: &mut Option<Origin>, created: &Origin, actor: &Origin) {
    if created != actor || o.is_some() {
        *o = Some(actor.clone());
    }
}

fn all_ids(c: &Circuit) -> Vec<String> {
    let mut v: Vec<String> = c.parts.iter().map(|p| p.reference.clone()).collect();
    v.extend(c.breadboard.boards.iter().map(|x| x.id.clone()));
    v.extend(c.breadboard.wires.iter().map(|x| x.id.clone()));
    v.extend(c.schematic.wires.iter().map(|x| x.id.clone()));
    v.extend(c.schematic.labels.iter().map(|x| x.id.clone()));
    v.extend(c.pcb.traces.iter().map(|x| x.id.clone()));
    v.extend(c.pcb.vias.iter().map(|x| x.id.clone()));
    v.extend(c.pcb.pours.iter().map(|x| x.id.clone()));
    v
}

fn color(c: Option<&str>, default: &str) -> Result<String, OpError> {
    let s = c.unwrap_or(default).trim().to_lowercase();
    if WIRE_COLORS.contains(&s.as_str()) {
        Ok(s)
    } else {
        Err(OpError::new(
            format!("unknown wire colour \"{s}\""),
            nearest(&s, WIRE_COLORS.iter().copied()),
        ))
    }
}

/// Apply one op atomically (nothing changes when it fails).
pub fn apply(c: &mut Circuit, op: Op, actor: &Origin) -> Result<OpResult, OpError> {
    let backup = c.clone();
    let r = apply_inner(c, op, actor);
    match r {
        Ok(res) => {
            c.rev += 1;
            c.normalize();
            Ok(res)
        }
        Err(e) => {
            *c = backup;
            Err(e)
        }
    }
}

fn ok(created: Vec<String>, message: impl Into<String>) -> Result<OpResult, OpError> {
    Ok(OpResult {
        created,
        message: message.into(),
        report: None,
    })
}

/// A PCB conversion; parts that did not fit are named in the message and
/// listed in the report (`{"off_board": [...]}`) so callers can warn.
fn converted(m: crate::pcb::Converted, done: &str) -> Result<OpResult, OpError> {
    if m.off_board.is_empty() {
        return ok(m.placed, done);
    }
    let n = m.off_board.len();
    Ok(OpResult {
        created: m.placed,
        message: format!(
            "{done}; {n} part{} did not fit on the board and {} parked beside it: {} (make the board bigger)",
            if n == 1 { "" } else { "s" },
            if n == 1 { "is" } else { "are" },
            m.off_board.join(", ")
        ),
        report: Some(serde_json::json!({ "off_board": m.off_board })),
    })
}

fn apply_inner(c: &mut Circuit, op: Op, actor: &Origin) -> Result<OpResult, OpError> {
    match op {
        Op::AddBreadboard {
            kind,
            id,
            at,
            split_rails,
        } => {
            let k = BoardKind::parse(&kind).ok_or_else(|| {
                OpError::new(
                    format!("unknown breadboard \"{kind}\""),
                    vec!["full".into(), "half".into(), "mini".into()],
                )
            })?;
            let id = id.unwrap_or_else(|| {
                Circuit::next_id("bb", c.breadboard.boards.iter().map(|b| b.id.as_str()))
            });
            if c.board(&id).is_some() {
                return Err(OpError::msg(format!("breadboard {id} already exists")));
            }
            let at = at.unwrap_or_else(|| {
                let y = c
                    .breadboard
                    .boards
                    .iter()
                    .map(|b| b.y + b.layout().size().1 + 3.0)
                    .fold(0.0, f64::max);
                [0.0, y]
            });
            c.breadboard.boards.push(Board {
                id: id.clone(),
                kind: k,
                x: at[0],
                y: at[1],
                split_rails: split_rails.unwrap_or(k == BoardKind::Full),
                origin: actor.clone(),
            });
            ok(vec![id.clone()], format!("added {kind} breadboard {id}"))
        }
        Op::PlacePart {
            part,
            reference,
            value,
            at,
            rot,
            span,
        } => {
            let def = library().resolve(&part)?;
            let r = match reference {
                Some(r) => {
                    let r = r.trim().to_string();
                    if r.is_empty()
                        || !r.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
                        || !r.chars().next().unwrap().is_ascii_alphabetic()
                    {
                        return Err(OpError::msg(format!(
                            "\"{r}\" is not a reference (letters then digits, e.g. R3)"
                        )));
                    }
                    if c.part(&r).is_some() {
                        return Err(OpError::new(
                            format!("{r} already exists"),
                            vec![c.next_ref(&def.prefix)],
                        ));
                    }
                    r
                }
                None => c.next_ref(&def.prefix),
            };
            let value = match value {
                Some(v) if !v.trim().is_empty() => {
                    normalise(def.value_kind, &v).map_err(OpError::msg)?
                }
                _ => def.default_value.clone(),
            };
            let bb = match &at {
                Some(l) => {
                    let p = loc_bb(c, l)?;
                    Some(BbPlace {
                        x: p[0],
                        y: p[1],
                        rot: norm_rot(rot.unwrap_or(0))?,
                        span: def
                            .bb
                            .stretch
                            .as_ref()
                            .map(|s| span.unwrap_or(s.default).clamp(s.min, s.max)),
                    })
                }
                None => None,
            };
            c.parts.push(Part {
                reference: r.clone(),
                part: def.id.clone(),
                value,
                origin: actor.clone(),
                edited: None,
                bb,
                sch: None,
                pcb: None,
                props: Default::default(),
            });
            crate::schematic::autoplace(c, true, actor);
            ok(vec![r.clone()], format!("placed {r} ({})", def.name))
        }
        Op::Move {
            reference,
            view,
            to,
            rot,
            span,
        } => {
            let p = c
                .part(&reference)
                .ok_or_else(|| {
                    OpError::new(
                        format!("no part \"{reference}\""),
                        nearest(&reference, c.parts.iter().map(|p| p.reference.as_str())),
                    )
                })?
                .clone();
            match view {
                View::Breadboard => {
                    let pos = loc_bb(c, &to)?;
                    let old = p.bb.clone();
                    let rot = match rot {
                        Some(r) => norm_rot(r as i32)?,
                        None => old.as_ref().map(|b| b.rot).unwrap_or(0),
                    };
                    let st = p.def().bb.stretch.clone();
                    let span = st.as_ref().map(|s| {
                        span.or(old.as_ref().and_then(|b| b.span))
                            .unwrap_or(s.default)
                            .clamp(s.min, s.max)
                    });
                    let q = c.part_mut(&reference).unwrap();
                    q.bb = Some(BbPlace {
                        x: pos[0],
                        y: pos[1],
                        rot,
                        span,
                    });
                    let o = q.origin.clone();
                    mark_edit(&mut q.edited, &o, actor);
                }
                View::Schematic => {
                    let pos = loc_xy(&to, "schematic")?;
                    let q = c.part_mut(&reference).unwrap();
                    let s = q.sch.get_or_insert(SchPlace {
                        x: 0.0,
                        y: 0.0,
                        rot: 0,
                        origin: actor.clone(),
                        edited: None,
                    });
                    s.x = crate::geom::snap(pos[0], 1.27);
                    s.y = crate::geom::snap(pos[1], 1.27);
                    if let Some(r) = rot {
                        s.rot = norm_rot(r as i32)?;
                    }
                    let o = s.origin.clone();
                    mark_edit(&mut s.edited, &o, actor);
                }
                View::Pcb => {
                    let pos = loc_xy(&to, "board")?;
                    let q = c.part_mut(&reference).unwrap();
                    let s = q.pcb.get_or_insert(PcbPlace {
                        x: 0.0,
                        y: 0.0,
                        rot: 0.0,
                        locked: false,
                        origin: actor.clone(),
                        edited: None,
                    });
                    s.x = pos[0];
                    s.y = pos[1];
                    if let Some(r) = rot {
                        s.rot = r.rem_euclid(360.0);
                    }
                    let o = s.origin.clone();
                    mark_edit(&mut s.edited, &o, actor);
                }
            }
            ok(vec![], format!("moved {reference}"))
        }
        Op::Rotate {
            reference,
            view,
            deg,
        } => {
            let p = c
                .part(&reference)
                .ok_or_else(|| {
                    OpError::new(
                        format!("no part \"{reference}\""),
                        nearest(&reference, c.parts.iter().map(|p| p.reference.as_str())),
                    )
                })?
                .clone();
            let d = deg.unwrap_or(90.0);
            let q = c.part_mut(&reference).unwrap();
            match view {
                View::Breadboard => {
                    let b = q.bb.as_mut().ok_or_else(|| {
                        OpError::msg(format!("{reference} is not on the breadboard"))
                    })?;
                    b.rot = norm_rot(b.rot + d as i32)?;
                    let o = p.origin.clone();
                    mark_edit(&mut q.edited, &o, actor);
                }
                View::Schematic => {
                    let s = q
                        .sch
                        .as_mut()
                        .ok_or_else(|| OpError::msg(format!("{reference} has no symbol")))?;
                    s.rot = norm_rot(s.rot + d as i32)?;
                    let o = s.origin.clone();
                    mark_edit(&mut s.edited, &o, actor);
                }
                View::Pcb => {
                    let s = q
                        .pcb
                        .as_mut()
                        .ok_or_else(|| OpError::msg(format!("{reference} is not on the board")))?;
                    s.rot = (s.rot + d).rem_euclid(360.0);
                    let o = s.origin.clone();
                    mark_edit(&mut s.edited, &o, actor);
                }
            }
            ok(vec![], format!("rotated {reference}"))
        }
        Op::Delete { id } => {
            if c.part(&id).is_some() {
                c.parts.retain(|p| p.reference != id);
                c.breadboard.wires.retain(|w| {
                    ![&w.a, &w.b]
                        .iter()
                        .any(|e| matches!(e, End::Pin(r) if r.part == id))
                });
                c.schematic
                    .wires
                    .retain(|w| w.a.part != id && w.b.part != id);
                c.schematic.labels.retain(|l| l.pin.part != id);
                c.links.retain(|l| l.a.part != id && l.b.part != id);
                return ok(vec![], format!("deleted {id}"));
            }
            let before = all_ids(c).len();
            if c.board(&id).is_some() {
                c.breadboard.boards.retain(|b| b.id != id);
                c.breadboard.wires.retain(|w| {
                    ![&w.a, &w.b]
                        .iter()
                        .any(|e| matches!(e, End::Hole { board, .. } if *board == id))
                });
            }
            c.breadboard.wires.retain(|w| w.id != id);
            c.schematic.wires.retain(|w| w.id != id);
            c.schematic.labels.retain(|w| w.id != id);
            c.pcb.traces.retain(|w| w.id != id);
            c.pcb.vias.retain(|w| w.id != id);
            c.pcb.pours.retain(|w| w.id != id);
            if all_ids(c).len() == before {
                let ids = all_ids(c);
                return Err(OpError::new(
                    format!("nothing called \"{id}\""),
                    nearest(&id, ids.iter().map(|s| s.as_str())),
                ));
            }
            ok(vec![], format!("deleted {id}"))
        }
        Op::Connect { a, b } => {
            let (pa, pb) = (resolve_pin(c, &a)?, resolve_pin(c, &b)?);
            if pa == pb {
                return Err(OpError::msg("a pin cannot connect to itself"));
            }
            if !c
                .links
                .iter()
                .any(|l| (l.a == pa && l.b == pb) || (l.a == pb && l.b == pa))
            {
                c.links.push(Link {
                    a: pa.clone(),
                    b: pb.clone(),
                    origin: actor.clone(),
                });
            }
            ok(vec![], format!("connected {pa} to {pb}"))
        }
        Op::Disconnect { a, b } => {
            let (pa, pb) = (resolve_pin(c, &a)?, resolve_pin(c, &b)?);
            let same = |x: &PinRef, y: &PinRef| (*x == pa && *y == pb) || (*x == pb && *y == pa);
            let n0 = c.links.len() + c.schematic.wires.len() + c.breadboard.wires.len();
            c.links.retain(|l| !same(&l.a, &l.b));
            c.schematic.wires.retain(|w| !same(&w.a, &w.b));
            c.breadboard
                .wires
                .retain(|w| !matches!((&w.a, &w.b), (End::Pin(x), End::Pin(y)) if same(x, y)));
            if c.links.len() + c.schematic.wires.len() + c.breadboard.wires.len() == n0 {
                return Err(OpError::msg(format!("{pa} and {pb} are not joined directly by a link or wire (delete the breadboard wire or label that joins them)")));
            }
            ok(vec![], format!("disconnected {pa} from {pb}"))
        }
        Op::AddWire {
            view,
            from,
            to,
            color: col,
        } => match view {
            View::Breadboard => {
                let end = |s: &str| -> Result<End, OpError> {
                    if s.contains(':') || !s.contains('.') {
                        let (board, hole, _) = resolve_hole(c, s)?;
                        Ok(End::Hole { board, hole })
                    } else {
                        Ok(End::Pin(resolve_pin(c, s)?))
                    }
                };
                let (a, b) = (end(&from)?, end(&to)?);
                if a == b {
                    return Err(OpError::msg("a wire needs two different ends"));
                }
                let id = Circuit::next_id("w", c.breadboard.wires.iter().map(|w| w.id.as_str()));
                c.breadboard.wires.push(BbWire {
                    id: id.clone(),
                    a,
                    b,
                    color: color(col.as_deref(), "yellow")?,
                    origin: actor.clone(),
                    edited: None,
                });
                ok(vec![id.clone()], format!("added wire {id}"))
            }
            View::Schematic => {
                let (a, b) = (resolve_pin(c, &from)?, resolve_pin(c, &to)?);
                crate::schematic::autoplace(c, true, actor);
                let id = Circuit::next_id("sw", c.schematic.wires.iter().map(|w| w.id.as_str()));
                c.schematic.wires.push(SchWire {
                    id: id.clone(),
                    a,
                    b,
                    pts: vec![],
                    origin: actor.clone(),
                });
                ok(vec![id.clone()], format!("added schematic wire {id}"))
            }
            View::Pcb => Err(OpError::new(
                "on the PCB, draw traces with add_trace",
                vec!["add_trace".into()],
            )),
        },
        Op::SetWireColor { id, color: col } => {
            let col = color(Some(&col), "")?;
            let w = c
                .breadboard
                .wires
                .iter_mut()
                .find(|w| w.id == id)
                .ok_or_else(|| OpError::msg(format!("no breadboard wire \"{id}\"")))?;
            w.color = col;
            let o = w.origin.clone();
            mark_edit(&mut w.edited, &o, actor);
            ok(vec![], format!("recoloured {id}"))
        }
        Op::SetValue { reference, value } => {
            let p = c
                .part_mut(&reference)
                .ok_or_else(|| OpError::msg(format!("no part \"{reference}\"")))?;
            p.value = normalise(p.def().value_kind, &value).map_err(OpError::msg)?;
            let o = p.origin.clone();
            mark_edit(&mut p.edited, &o, actor);
            if p.edited.is_none() {
                p.edited = Some(actor.clone());
            }
            ok(vec![], format!("{reference} = {}", p.value))
        }
        Op::SetLabel { pin, name } => {
            let r = resolve_pin(c, &pin)?;
            let name = name.trim().to_string();
            if name.is_empty() || name.contains(char::is_whitespace) {
                return Err(OpError::msg(format!(
                    "\"{name}\" is not a net name (no spaces)"
                )));
            }
            crate::schematic::autoplace(c, true, actor);
            let power = is_power_name(&name);
            let at = crate::schematic::label_at(c, &r, power).unwrap_or([0.0, 0.0]);
            let id = Circuit::next_id("l", c.schematic.labels.iter().map(|l| l.id.as_str()));
            c.schematic.labels.push(SchLabel {
                id: id.clone(),
                net: name.clone(),
                pin: r.clone(),
                at,
                power,
                origin: actor.clone(),
            });
            ok(vec![id], format!("{r} is on net {name}"))
        }
        Op::SetBoardSize { w, h, auto } => {
            if auto.unwrap_or(false) || (w.is_none() && h.is_none()) {
                let b =
                    crate::geom::bbox_of(c.parts.iter().filter_map(|p| c.courtyard(p)).flatten())
                        .ok_or_else(|| OpError::msg("no footprints on the board to fit"))?;
                let m = c.pcb.rules.edge_clearance + 1.0;
                c.pcb.board = Some(Outline {
                    w: (b[2] + m).ceil(),
                    h: (b[3] + m).ceil(),
                    origin: actor.clone(),
                });
            } else {
                let (w, h) = (
                    w.ok_or_else(|| OpError::msg("set_board_size needs w and h (mm)"))?,
                    h.ok_or_else(|| OpError::msg("set_board_size needs w and h (mm)"))?,
                );
                if !(5.0..=500.0).contains(&w) || !(5.0..=500.0).contains(&h) {
                    return Err(OpError::msg("board size must be 5–500 mm"));
                }
                c.pcb.board = Some(Outline {
                    w,
                    h,
                    origin: actor.clone(),
                });
            }
            let b = c.pcb.board.as_ref().unwrap();
            ok(vec![], format!("board {} × {} mm", b.w, b.h))
        }
        Op::SetRule { name, value } => {
            let r = &mut c.pcb.rules;
            let slot = match name.as_str() {
                "clearance" => &mut r.clearance,
                "signal_width" => &mut r.signal_width,
                "power_width" => &mut r.power_width,
                "via_diameter" => &mut r.via_diameter,
                "via_drill" => &mut r.via_drill,
                "min_width" => &mut r.min_width,
                "min_drill" => &mut r.min_drill,
                "min_annular" => &mut r.min_annular,
                "edge_clearance" => &mut r.edge_clearance,
                "mask_expansion" => &mut r.mask_expansion,
                _ => {
                    return Err(OpError::new(
                        format!("unknown rule \"{name}\""),
                        nearest(
                            &name,
                            [
                                "clearance",
                                "signal_width",
                                "power_width",
                                "via_diameter",
                                "via_drill",
                                "min_width",
                                "min_drill",
                                "min_annular",
                                "edge_clearance",
                                "mask_expansion",
                            ],
                        ),
                    ))
                }
            };
            if !(0.0..=10.0).contains(&value) {
                return Err(OpError::msg("rule values are millimetres between 0 and 10"));
            }
            *slot = value;
            ok(vec![], format!("{name} = {value} mm"))
        }
        Op::Autoplace { view } => match view {
            View::Schematic => {
                crate::schematic::autoplace(c, false, &Origin::tool("schematic"));
                ok(vec![], "laid out the schematic")
            }
            View::Breadboard => {
                let made = crate::autobb::place(c, None, &Origin::tool("auto-breadboard"))?;
                ok(made, "placed parts on the breadboard")
            }
            View::Pcb => {
                let size = c.pcb.board.as_ref().map(|b| (b.w, b.h));
                let made = crate::pcb::convert(c, size, actor)?;
                converted(made, "placed footprints")
            }
        },
        Op::Autoroute { view, passes } => match view {
            View::Schematic => {
                let made = crate::schematic::autoroute(c, &Origin::tool("schematic"));
                ok(made, "drew the schematic connections")
            }
            View::Breadboard => {
                let made = crate::autobb::wire(c, &Origin::tool("auto-breadboard"))?;
                ok(made, "added jumper wires")
            }
            View::Pcb => {
                if c.pcb.board.is_none() {
                    return Err(OpError::new(
                        "convert to a PCB first",
                        vec!["convert_to_pcb".into()],
                    ));
                }
                let mut o = crate::router::RouteOptions::default();
                if let Some(p) = passes {
                    o.passes = p.clamp(1, 20);
                }
                let rep = crate::router::autoroute(c, &o, &mut |_| true);
                let msg = if rep.failed.is_empty() {
                    format!(
                        "routed every net ({} traces, {} vias) in {} ms",
                        rep.traces, rep.vias, rep.elapsed_ms
                    )
                } else {
                    format!(
                        "{} nets could not be routed: {}",
                        rep.failed.len(),
                        rep.failed.join(", ")
                    )
                };
                Ok(OpResult {
                    created: vec![],
                    message: msg,
                    report: Some(serde_json::to_value(&rep).unwrap()),
                })
            }
        },
        Op::AutoBreadboard { board } => {
            let made = crate::autobb::run(c, board.as_deref(), &Origin::tool("auto-breadboard"))?;
            ok(made, "built the circuit on a breadboard")
        }
        Op::ConvertToPcb { w, h } => {
            let size = match (w, h) {
                (Some(w), Some(h)) => Some((w, h)),
                (None, None) => None,
                _ => {
                    return Err(OpError::msg(
                        "give both w and h, or neither to fit the board",
                    ))
                }
            };
            let made = crate::pcb::convert(c, size, actor)?;
            converted(made, "converted to a PCB")
        }
        Op::AddTrace {
            layer,
            points,
            net,
            width,
        } => {
            if points.len() < 2 {
                return Err(OpError::msg("a trace needs at least two points"));
            }
            let n = c.netlist();
            let net = match net {
                Some(n) => n,
                None => {
                    let cu = crate::pcb::copper(c, &n);
                    cu.iter()
                        .find(|x| {
                            x.kind == crate::pcb::Kind::Pad
                                && x.on(layer)
                                && x.shape.point_dist(points[0]) <= 0.0
                        })
                        .map(|x| x.net.clone())
                        .unwrap_or_default()
                }
            };
            let w = width.unwrap_or_else(|| crate::pcb::width_for(c, &n, &net));
            let id = Circuit::next_id("t", c.pcb.traces.iter().map(|t| t.id.as_str()));
            c.pcb.traces.push(Trace {
                id: id.clone(),
                net,
                layer,
                w,
                pts: points,
                origin: actor.clone(),
                edited: None,
            });
            ok(vec![id], "added trace")
        }
        Op::AddVia { at, net } => {
            let id = Circuit::next_id("v", c.pcb.vias.iter().map(|t| t.id.as_str()));
            let r = &c.pcb.rules;
            c.pcb.vias.push(Via {
                id: id.clone(),
                net: net.unwrap_or_default(),
                at,
                d: r.via_diameter,
                drill: r.via_drill,
                origin: actor.clone(),
            });
            ok(vec![id], "added via")
        }
        Op::AddPour { net, layer } => {
            let id = Circuit::next_id("p", c.pcb.pours.iter().map(|t| t.id.as_str()));
            c.pcb.pours.push(Pour {
                id: id.clone(),
                net,
                layer,
                origin: actor.clone(),
            });
            ok(vec![id], "added copper pour")
        }
        Op::RunErc {} => {
            let issues = c.erc();
            Ok(OpResult {
                created: vec![],
                message: format!("{} ERC findings", issues.len()),
                report: Some(serde_json::to_value(&issues).unwrap()),
            })
        }
        Op::RunDrc {} => {
            let issues = c.drc();
            Ok(OpResult {
                created: vec![],
                message: format!("{} DRC findings", issues.len()),
                report: Some(serde_json::to_value(&issues).unwrap()),
            })
        }
    }
}

/// Apply a batch: failed ops are reported and skipped.
pub fn apply_all(c: &mut Circuit, ops: Vec<Value>, actor: &Origin) -> ApplyReport {
    let mut rep = ApplyReport::default();
    for (i, v) in ops.into_iter().enumerate() {
        match parse_op(v).and_then(|op| apply(c, op, actor)) {
            Ok(r) => {
                rep.applied += 1;
                rep.created.extend(r.created.iter().cloned());
                rep.results.push(r);
            }
            Err(e) => rep.errors.push(OpFailure { index: i, error: e }),
        }
    }
    rep.rev = c.rev;
    rep
}

/// Compact description of the ops for model prompts.
pub fn ops_schema() -> Value {
    json!({
        "about": "Circuit ops. Pins are REF.PIN with a pin name or number (U1.GPIO2, R1.1). Holes are BOARD:HOLE (bb1:a12): rows a-e and f-j split by the centre channel, columns 1-63 (full) / 30 (half) / 17 (mini), rails tp tn (top + -) and bp bn (bottom + -). A part's `at` hole is where its pin 1 goes. Views: breadboard, schematic, pcb. PCB units are mm.",
        "ops": {
            "add_breadboard": "kind full|half|mini, id?, at? [x,y]",
            "place_part": "part (library id), ref?, value? (220, 4k7, 100n, red), at? hole or [x,y] (omit = not on the breadboard yet), rot? 0|90|180|270, span? lead span for resistors/diodes",
            "move": "ref, view?, to (hole, or [x,y] mm for schematic/pcb), rot?, span?",
            "rotate": "ref, view?, deg? (default 90)",
            "delete": "id (part ref, wire w1, schematic wire sw1, label l1, trace t1, via v1, board bb1)",
            "connect": "a, b: join two pins logically (drawn later in each view)",
            "disconnect": "a, b",
            "add_wire": "view breadboard|schematic, from, to (holes or pins), color? (black red orange yellow green blue purple white brown grey)",
            "set_wire_color": "id, color",
            "set_value": "ref, value",
            "set_label": "pin, name: put the pin on a named net (GND, 3V3, SDA)",
            "set_board_size": "w, h mm, or auto true",
            "set_rule": "name (clearance signal_width power_width via_diameter via_drill min_width min_drill edge_clearance), value mm",
            "autoplace": "view: lay out parts in that view",
            "autoroute": "view: breadboard = jumpers, schematic = wires/labels, pcb = route traces; passes?",
            "auto_breadboard": "board? full|half: place every part on a breadboard and wire it",
            "convert_to_pcb": "w?, h? mm (omit to fit)",
            "add_trace": "layer top|bottom, points [[x,y],...], net?, width?",
            "add_via": "at [x,y], net?",
            "add_pour": "net, layer?",
            "run_erc": "electrical check",
            "run_drc": "board check"
        },
        "example": [
            {"op": "place_part", "part": "led-5mm", "value": "red"},
            {"op": "place_part", "part": "resistor", "value": "220"},
            {"op": "connect", "a": "U1.GPIO2", "b": "R1.1"},
            {"op": "connect", "a": "R1.2", "b": "D1.A"},
            {"op": "connect", "a": "D1.K", "b": "U1.GND"},
            {"op": "auto_breadboard"}
        ]
    })
}
