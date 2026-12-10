//! Exports: KiCad (.kicad_sch, .kicad_pcb, .net), Gerber + Excellon, pick
//! and place CSV, BOM (CSV and an `@part-sku` Markdown note), Specctra DSN
//! for Freerouting, SVG/PNG snapshots of each view and a ```wiring block.

mod gerber;
mod kicad;
mod scene;

pub use gerber::{drill, gerbers};
pub use kicad::{kicad_netlist, kicad_pcb, kicad_sch};
pub use scene::{png, svg};

use crate::geom::num;
use crate::model::{Circuit, End, Layer};
use std::collections::BTreeMap;
use std::fmt::Write;

/// KiCad string literal.
pub(crate) fn q(s: &str) -> String {
    let mut o = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// Deterministic UUID from the circuit name and an element key (FNV-1a 128).
pub(crate) fn uuid(name: &str, key: &str) -> String {
    let mut h: u128 = 0x6c62272e07bb014262b821756295c58d;
    for b in name.bytes().chain([0u8]).chain(key.bytes()) {
        h ^= b as u128;
        h = h.wrapping_mul(0x0000000001000000000000000000013B);
    }
    let x = format!("{h:032x}");
    format!(
        "{}-{}-4{}-a{}-{}",
        &x[0..8],
        &x[8..12],
        &x[13..16],
        &x[17..20],
        &x[20..32]
    )
}

/// Compact value for SKUs: "220Ω" → "220R", "4.7kΩ" → "4K7", "100nF" → "100NF".
fn sku_value(v: &str) -> String {
    let v = v.replace('Ω', "R").replace('µ', "U").replace(' ', "");
    let v = if let Some((a, b)) = v.split_once('.') {
        let unit: String = b.chars().skip_while(|c| c.is_ascii_digit()).collect();
        let frac: String = b.chars().take_while(|c| c.is_ascii_digit()).collect();
        let m = unit
            .chars()
            .next()
            .map(|c| c.to_string())
            .unwrap_or_default();
        format!(
            "{a}{}{frac}{}",
            if m.is_empty() || m == "R" {
                "R".into()
            } else {
                m.clone()
            },
            if unit.len() > 1 { &unit[1..] } else { "" }
        )
    } else {
        v
    };
    let v = v.to_uppercase();
    v.strip_suffix("KR")
        .map(|x| format!("{x}K"))
        .or_else(|| v.strip_suffix("MR").map(|x| format!("{x}M")))
        .unwrap_or(v)
}

pub fn sku_of(p: &crate::model::Part) -> String {
    if let Some(s) = p.props.get("sku") {
        return s.clone();
    }
    let d = p.def();
    match d.sku_hints.first() {
        Some(h) => h.replace("{value}", &sku_value(&p.value)),
        None => d.id.to_uppercase(),
    }
}

fn bom_groups(c: &Circuit) -> Vec<(String, Vec<String>, String, String, String)> {
    let mut g: BTreeMap<(String, String, String), Vec<String>> = BTreeMap::new();
    for p in &c.parts {
        g.entry((sku_of(p), p.value.clone(), p.part.clone()))
            .or_default()
            .push(p.reference.clone());
    }
    g.into_iter()
        .map(|((sku, value, part), mut refs)| {
            refs.sort_by(|a, b| crate::model::natural_cmp(a, b));
            let d = crate::library::library().get(&part).unwrap();
            (sku, refs, value, d.name.clone(), d.footprint.kicad.clone())
        })
        .collect()
}

fn csv(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// BOM as CSV (columns `sku`, `qty`, `ref` read by the inventory's BOM import).
pub fn bom_csv(c: &Circuit) -> String {
    let mut o = String::from("sku,qty,ref,value,part,footprint\n");
    for (sku, refs, value, name, fp) in bom_groups(c) {
        let _ = writeln!(
            o,
            "{},{},{},{},{},{}",
            csv(&sku),
            refs.len(),
            csv(&refs.join(" ")),
            csv(&value),
            csv(&name),
            csv(&fp)
        );
    }
    o
}

/// BOM note with `@part-sku(SKU) xN REFS` lines for the inventory.
pub fn bom_markdown(c: &Circuit) -> String {
    let mut o = format!("# BOM: {}\n\n", c.name);
    for (sku, refs, value, name, _) in bom_groups(c) {
        let _ = writeln!(
            o,
            "- @part-sku({sku}) x{} {} — {name}{}",
            refs.len(),
            refs.join(" "),
            if value.is_empty() {
                String::new()
            } else {
                format!(", {value}")
            }
        );
    }
    o
}

/// Pick and place (JLCPCB-style columns; mm, y as in the Gerbers).
pub fn pick_and_place_csv(c: &Circuit) -> String {
    let mut o = String::from("Designator,Val,Package,Mid X,Mid Y,Rotation,Layer\n");
    for p in &c.parts {
        let Some(pl) = &p.pcb else { continue };
        let pkg = p
            .def()
            .footprint
            .kicad
            .split(':')
            .nth(1)
            .unwrap_or("")
            .to_string();
        let _ = writeln!(
            o,
            "{},{},{},{},{},{},Top",
            p.reference,
            csv(&p.value),
            csv(&pkg),
            num(pl.x),
            num(-pl.y),
            num(pl.rot)
        );
    }
    o
}

fn dsn_name(s: &str) -> String {
    let t: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "_+-.:/".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    if t.is_empty() {
        "_".into()
    } else {
        t
    }
}

/// Specctra DSN for Freerouting (optional; see docs/circuits.md). Units µm, y up.
pub fn specctra_dsn(c: &Circuit) -> String {
    let n = c.netlist();
    let r = &c.pcb.rules;
    let um = |v: f64| format!("{}", (v * 1000.0).round() as i64);
    let mut o = String::new();
    let _ = writeln!(o, "(pcb {}\n  (resolution um 10)\n  (unit um)\n  (structure\n    (layer F.Cu (type signal) (property (index 0)))\n    (layer B.Cu (type signal) (property (index 1)))", dsn_name(&format!("{}.dsn", c.name)));
    if let Some(b) = &c.pcb.board {
        let _ = writeln!(
            o,
            "    (boundary (path pcb 0  0 0  {w} 0  {w} -{h}  0 -{h}  0 0))",
            w = um(b.w),
            h = um(b.h)
        );
    }
    let via = format!("Via[0-1]_{}:{}_um", um(r.via_diameter), um(r.via_drill));
    let _ = writeln!(
        o,
        "    (via {})\n    (rule (width {}) (clearance {}))\n  )\n  (placement",
        q(&via),
        um(r.signal_width),
        um(r.clearance)
    );
    let mut by_img: BTreeMap<String, Vec<&crate::model::Part>> = BTreeMap::new();
    for p in c.parts.iter().filter(|p| p.pcb.is_some()) {
        by_img
            .entry(format!("{}@{}", p.part, p.def().footprint.kicad))
            .or_default()
            .push(p);
    }
    for (img, ps) in &by_img {
        let _ = write!(o, "    (component {}", q(&dsn_name(img)));
        for p in ps {
            let pl = p.pcb.as_ref().unwrap();
            let _ = write!(
                o,
                "\n      (place {} {} {} front {} (PN {}))",
                dsn_name(&p.reference),
                um(pl.x),
                um(-pl.y),
                num(pl.rot),
                q(&dsn_name(&p.value))
            );
        }
        o.push_str(")\n");
    }
    o.push_str("  )\n  (library\n");
    let mut stacks: BTreeMap<String, String> = BTreeMap::new();
    for (img, ps) in &by_img {
        let d = ps[0].def();
        let _ = write!(o, "    (image {}", q(&dsn_name(img)));
        let mut count: BTreeMap<&str, usize> = BTreeMap::new();
        for pad in d.footprint.pads.iter().filter(|p| !p.num.is_empty()) {
            let k = count.entry(pad.num.as_str()).or_default();
            let id = if *k == 0 {
                pad.num.clone()
            } else {
                format!("{}@{k}", pad.num)
            };
            *k += 1;
            let (w, h) = (pad.size[0], pad.size[1]);
            let (stack, shape) = match pad.shape {
                crate::library::PadShape::Circle => (
                    format!("Round[A]Pad_{}_um", um(w)),
                    format!("(circle {{L}} {})", um(w)),
                ),
                _ if pad.drill.is_none() => (
                    format!("Rect[T]Pad_{}x{}_um", um(w), um(h)),
                    format!(
                        "(rect {{L}} -{} -{} {} {})",
                        um(w / 2.0),
                        um(h / 2.0),
                        um(w / 2.0),
                        um(h / 2.0)
                    ),
                ),
                _ => (
                    format!("Rect[A]Pad_{}x{}_um", um(w), um(h)),
                    format!(
                        "(rect {{L}} -{} -{} {} {})",
                        um(w / 2.0),
                        um(h / 2.0),
                        um(w / 2.0),
                        um(h / 2.0)
                    ),
                ),
            };
            let layers: &[&str] = if pad.drill.is_some() {
                &["F.Cu", "B.Cu"]
            } else {
                &["F.Cu"]
            };
            stacks.entry(stack.clone()).or_insert_with(|| {
                layers
                    .iter()
                    .map(|l| format!("(shape {})", shape.replace("{L}", l)))
                    .collect::<Vec<_>>()
                    .join(" ")
            });
            let _ = write!(
                o,
                "\n      (pin {} {} {} {})",
                q(&stack),
                q(&id),
                um(pad.at[0]),
                um(-pad.at[1])
            );
        }
        o.push_str(")\n");
    }
    for (name, shapes) in &stacks {
        let _ = writeln!(o, "    (padstack {} {} (attach off))", q(name), shapes);
    }
    let _ = writeln!(o, "    (padstack {} (shape (circle F.Cu {d})) (shape (circle B.Cu {d})) (attach off))\n  )\n  (network", q(&via), d = um(r.via_diameter));
    for net in &n.nets {
        let mut pins = Vec::new();
        for p in &net.pins {
            if let Some(pad) = c.pad_of(p) {
                let s = format!("{}-{}", dsn_name(&p.part), pad);
                if !pins.contains(&s) {
                    pins.push(s);
                }
            }
        }
        let _ = writeln!(
            o,
            "    (net {} (pins {}))",
            q(&dsn_name(&net.name)),
            pins.join(" ")
        );
    }
    let names: Vec<String> = n.nets.iter().map(|x| q(&dsn_name(&x.name))).collect();
    let _ = writeln!(o, "    (class kicad_default \"\" {} (circuit (use_via {})) (rule (width {}) (clearance {})))\n  )\n  (wiring)\n)", names.join(" "), q(&via), um(r.signal_width), um(r.clearance));
    o
}

/// The breadboard wiring as a Markdown ```wiring block for notes.
pub fn wiring_markdown(c: &Circuit) -> String {
    let n = c.netlist();
    let view = crate::views::breadboard_with(c, &n);
    let one_board = c.breadboard.boards.len() == 1;
    let describe = |e: &End| -> String {
        match e {
            End::Pin(r) => {
                let name = c
                    .part(&r.part)
                    .and_then(|p| p.def().pin(&r.pin))
                    .map(|d| d.name.clone())
                    .unwrap_or_else(|| r.pin.clone());
                format!("{} {}", r.part, name)
            }
            End::Hole { board, hole } => {
                let hname = if one_board {
                    hole.clone()
                } else {
                    format!("{board} {hole}")
                };
                let Some(b) = c.board(board) else {
                    return hname;
                };
                let l = b.layout();
                let g = l.group_of(hole).unwrap_or_default();
                let pin = view
                    .parts
                    .iter()
                    .flat_map(|p| p.pins.iter().map(move |q| (p, q)))
                    .find(|(_, q)| {
                        q.hole
                            .as_ref()
                            .and_then(|h| h.split_once(':'))
                            .map(|(bb, hh)| {
                                bb == board && l.group_of(hh).as_deref() == Some(g.as_str())
                            })
                            .unwrap_or(false)
                    });
                match pin {
                    Some((p, q)) => format!("{} {} ({hname})", p.reference, q.name),
                    None if hole.starts_with("tp")
                        || hole.starts_with("tn")
                        || hole.starts_with("bp")
                        || hole.starts_with("bn") =>
                    {
                        let net = view
                            .boards
                            .iter()
                            .find(|x| x.id == *board)
                            .and_then(|x| x.holes.iter().find(|h| h.id == *hole))
                            .and_then(|h| h.net.clone())
                            .filter(|x| !x.starts_with('~'));
                        format!(
                            "{} ({hname})",
                            net.map(|x| format!("{x} rail"))
                                .unwrap_or_else(|| l.describe(hole))
                        )
                    }
                    None => hname,
                }
            }
        }
    };
    let mut o = String::from("```wiring\n");
    for w in &c.breadboard.wires {
        let net = view
            .wires
            .iter()
            .find(|x| x.id == w.id)
            .and_then(|x| x.net.clone())
            .filter(|x| !x.starts_with('~'));
        let _ = writeln!(
            o,
            "{} -> {} : {}{}",
            describe(&w.a).replace("->", "→"),
            describe(&w.b).replace("->", "→"),
            w.color,
            net.map(|x| format!("  # {x}")).unwrap_or_default()
        );
    }
    o.push_str("```\n");
    o
}

/// Copper pour fill on a layer: rectangles (as polygons) on a 0.25 mm grid,
/// keeping clearance from other nets and the board edge.
pub fn pour_fill(c: &Circuit, layer: Layer) -> Vec<(Vec<crate::geom::P>, String)> {
    let pours: Vec<&crate::model::Pour> = c.pcb.pours.iter().filter(|p| p.layer == layer).collect();
    let Some(b) = &c.pcb.board else { return vec![] };
    if pours.is_empty() {
        return vec![];
    }
    let n = c.netlist();
    let cu = crate::pcb::copper(c, &n);
    let g = 0.25;
    let r = &c.pcb.rules;
    let mut out = Vec::new();
    for pour in pours {
        let others: Vec<&crate::pcb::Copper> = cu
            .iter()
            .filter(|x| x.on(layer) && x.net != pour.net)
            .collect();
        let nx = (b.w / g) as usize;
        let ny = (b.h / g) as usize;
        let keep = r.edge_clearance + g;
        for y in 0..ny {
            let mut run: Option<usize> = None;
            for x in 0..=nx {
                let p = [x as f64 * g + g / 2.0, y as f64 * g + g / 2.0];
                let ok = x < nx
                    && p[0] > keep
                    && p[1] > keep
                    && p[0] < b.w - keep
                    && p[1] < b.h - keep
                    && others
                        .iter()
                        .all(|o| o.shape.point_dist(p) > r.clearance + g * 0.75);
                match (ok, run) {
                    (true, None) => run = Some(x),
                    (false, Some(s)) => {
                        let (x0, x1, y0, y1) =
                            (s as f64 * g, x as f64 * g, y as f64 * g, (y + 1) as f64 * g);
                        out.push((
                            vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]],
                            pour.net.clone(),
                        ));
                        run = None;
                    }
                    _ => {}
                }
            }
        }
    }
    out
}
