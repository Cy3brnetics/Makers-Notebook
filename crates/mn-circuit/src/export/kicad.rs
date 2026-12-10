//! KiCad 7 s-expression files (KiCad 7, 8 and 9 open them): `.kicad_sch`
//! with embedded symbol definitions, `.kicad_pcb` with embedded footprints,
//! and the `.net` netlist. UUIDs are derived from the circuit, so exports are
//! reproducible and footprints link to their schematic symbols.

use super::{q, uuid};
use crate::geom::{num, Prim, P};
use crate::library::{PadShape, PartDef, SymbolDef};
use crate::model::{Circuit, Layer};
use crate::netlist::voltage_of_name;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

fn xy(p: P) -> String {
    format!("{} {}", num(p[0]), num(p[1]))
}

fn font(size: f64) -> String {
    format!("(effects (font (size {s} {s})))", s = num(size))
}

fn sym_prim(p: &Prim) -> String {
    let stroke = |w: f64| format!("(stroke (width {}) (type default))", num(w));
    match p {
        Prim::Line { a, b, w } => format!(
            "(polyline (pts (xy {}) (xy {})) {} (fill (type none)))",
            xy(*a),
            xy(*b),
            stroke(*w)
        ),
        Prim::Rect { a, b, w, fill } => format!(
            "(rectangle (start {}) (end {}) {} (fill (type {})))",
            xy(*a),
            xy(*b),
            stroke(*w),
            if *fill { "background" } else { "none" }
        ),
        Prim::Circle { c, r, w, fill } => format!(
            "(circle (center {}) (radius {}) {} (fill (type {})))",
            xy(*c),
            num(*r),
            stroke(*w),
            if *fill { "outline" } else { "none" }
        ),
        Prim::Arc { a, m, b, w } => format!(
            "(arc (start {}) (mid {}) (end {}) {} (fill (type none)))",
            xy(*a),
            xy(*m),
            xy(*b),
            stroke(*w)
        ),
        Prim::Poly {
            pts,
            w,
            fill,
            closed,
        } => {
            let mut v: Vec<String> = pts.iter().map(|p| format!("(xy {})", xy(*p))).collect();
            if *closed && pts.len() > 2 {
                v.push(format!("(xy {})", xy(pts[0])));
            }
            format!(
                "(polyline (pts {}) {} (fill (type {})))",
                v.join(" "),
                stroke(*w),
                if *fill { "outline" } else { "none" }
            )
        }
        Prim::Text { at, s, size, .. } => {
            format!("(text {} (at {} 0) {})", q(s), xy(*at), font(*size))
        }
    }
}

fn lib_symbol(id: &str, s: &SymbolDef, def: &PartDef) -> String {
    let short = id.split(':').nth(1).unwrap_or(id);
    let mut o = String::new();
    let _ = writeln!(
        o,
        "    (symbol {} {}(pin_names (offset 1.016){}) (in_bom yes) (on_board yes)",
        q(id),
        if s.show_pin_numbers {
            ""
        } else {
            "(pin_numbers hide) "
        },
        if s.show_pin_names { "" } else { " hide" }
    );
    let _ = writeln!(
        o,
        "      (property \"Reference\" {} (at {} 0) {})",
        q(&def.prefix),
        xy([s.bbox[2] + 1.27, 1.27]),
        font(1.27)
    );
    let _ = writeln!(
        o,
        "      (property \"Value\" {} (at {} 0) {})",
        q(short),
        xy([s.bbox[2] + 1.27, -1.27]),
        font(1.27)
    );
    let _ = writeln!(
        o,
        "      (property \"Footprint\" {} (at 0 0 0) (effects (font (size 1.27 1.27)) hide))",
        q(&def.footprint.kicad)
    );
    let _ = writeln!(
        o,
        "      (property \"Datasheet\" \"~\" (at 0 0 0) (effects (font (size 1.27 1.27)) hide))"
    );
    let _ = writeln!(o, "      (symbol {}", q(&format!("{short}_0_1")));
    for b in &s.body {
        let _ = writeln!(o, "        {}", sym_prim(b));
    }
    let _ = writeln!(o, "      )");
    let _ = writeln!(o, "      (symbol {}", q(&format!("{short}_1_1")));
    for p in &s.pins {
        let _ = writeln!(
            o,
            "        (pin {} line (at {} {}) (length {}) (name {} {}) (number {} {}))",
            p.kind.kicad(),
            xy(p.at),
            p.dir,
            num(p.len),
            q(&p.name),
            font(1.27),
            q(&p.pad),
            font(1.27)
        );
    }
    let _ = writeln!(o, "      )\n    )");
    o
}

fn power_symbol(net: &str) -> String {
    let gnd = voltage_of_name(net) == Some(0.0);
    let body = if gnd {
        "(polyline (pts (xy 0 0) (xy 0 -1.27) (xy 1.27 -1.27) (xy 0 -2.54) (xy -1.27 -1.27) (xy 0 -1.27)) (stroke (width 0) (type default)) (fill (type none)))".to_string()
    } else {
        "(polyline (pts (xy -0.762 1.27) (xy 0 2.54)) (stroke (width 0) (type default)) (fill (type none)))\n        (polyline (pts (xy 0 0) (xy 0 2.54)) (stroke (width 0) (type default)) (fill (type none)))\n        (polyline (pts (xy 0 2.54) (xy 0.762 1.27)) (stroke (width 0) (type default)) (fill (type none)))".to_string()
    };
    let id = format!("power:{net}");
    format!(
        "    (symbol {} (power) (pin_names (offset 0) hide) (in_bom yes) (on_board yes)\n      (property \"Reference\" \"#PWR\" (at 0 -3.81 0) (effects (font (size 1.27 1.27)) hide))\n      (property \"Value\" {} (at 0 {} 0) {})\n      (property \"Footprint\" \"\" (at 0 0 0) (effects (font (size 1.27 1.27)) hide))\n      (property \"Datasheet\" \"\" (at 0 0 0) (effects (font (size 1.27 1.27)) hide))\n      (symbol {}\n        {body}\n      )\n      (symbol {}\n        (pin power_in line (at 0 0 {}) (length 0) hide (name {} {}) (number \"1\" {}))\n      )\n    )\n",
        q(&id),
        q(net),
        if gnd { "-3.81" } else { "3.81" },
        font(1.27),
        q(&format!("{net}_0_1")),
        q(&format!("{net}_1_1")),
        if gnd { 270 } else { 90 },
        q(net),
        font(1.27),
        font(1.27),
    )
}

pub fn kicad_sch(c: &Circuit) -> String {
    let root = uuid(&c.name, "sheet");
    let mut o = String::new();
    let _ = writeln!(o, "(kicad_sch (version 20230121) (generator mn_circuit)\n  (uuid {root})\n  (paper \"A3\")\n  (title_block (title {}) (comment 1 \"Made with Maker's Notebook (mn-circuit)\"))", q(&c.name));
    // Library cache.
    let mut libs: BTreeMap<String, String> = BTreeMap::new();
    for p in &c.parts {
        let d = p.def();
        libs.entry(d.symbol.kicad.clone())
            .or_insert_with(|| lib_symbol(&d.symbol.kicad, &d.symbol, d));
    }
    let powers: BTreeSet<String> = c
        .schematic
        .labels
        .iter()
        .filter(|l| l.power)
        .map(|l| l.net.clone())
        .collect();
    for net in &powers {
        libs.insert(format!("power:{net}"), power_symbol(net));
    }
    o.push_str("  (lib_symbols\n");
    for v in libs.values() {
        o.push_str(v);
    }
    o.push_str("  )\n");
    // Wires (schematic wires, then label stubs).
    let wire = |o: &mut String, a: P, b: P, key: &str| {
        let _ = writeln!(
            o,
            "  (wire (pts (xy {}) (xy {})) (stroke (width 0) (type default)) (uuid {}))",
            xy(a),
            xy(b),
            uuid(&c.name, key)
        );
    };
    for w in &c.schematic.wires {
        let (Some((a, _)), Some((b, _))) = (
            c.sch_pin(&w.a.part, &w.a.pin),
            c.sch_pin(&w.b.part, &w.b.pin),
        ) else {
            continue;
        };
        let mut pts = vec![a];
        pts.extend(w.pts.iter().copied());
        pts.push(b);
        for (i, s) in pts.windows(2).enumerate() {
            if crate::geom::dist(s[0], s[1]) > 1e-6 {
                wire(&mut o, s[0], s[1], &format!("w:{}:{i}", w.id));
            }
        }
    }
    let mut pwr = 0;
    let mut pwr_syms = String::new();
    for l in &c.schematic.labels {
        let Some((at, dir)) = c.sch_pin(&l.pin.part, &l.pin.pin) else {
            continue;
        };
        if crate::geom::dist(at, l.at) > 1e-6 {
            wire(&mut o, at, l.at, &format!("l:{}", l.id));
        }
        if l.power {
            pwr += 1;
            let u = uuid(&c.name, &format!("pwr:{}", l.id));
            let gnd = voltage_of_name(&l.net) == Some(0.0);
            let _ = writeln!(
                pwr_syms,
                "  (symbol (lib_id {}) (at {} 0) (unit 1) (in_bom yes) (on_board yes) (dnp no)\n    (uuid {u})\n    (property \"Reference\" \"#PWR{pwr:02}\" (at {} 0) (effects (font (size 1.27 1.27)) hide))\n    (property \"Value\" {} (at {} 0) {})\n    (property \"Footprint\" \"\" (at {} 0) (effects (font (size 1.27 1.27)) hide))\n    (property \"Datasheet\" \"\" (at {} 0) (effects (font (size 1.27 1.27)) hide))\n    (pin \"1\" (uuid {}))\n    (instances (project {} (path \"/{root}\" (reference \"#PWR{pwr:02}\") (unit 1))))\n  )",
                q(&format!("power:{}", l.net)),
                xy(l.at),
                xy(l.at),
                q(&l.net),
                xy([l.at[0], l.at[1] + if gnd { 3.81 } else { -3.81 }]),
                font(1.27),
                xy(l.at),
                xy(l.at),
                uuid(&c.name, &format!("pwrpin:{}", l.id)),
                q(&c.name),
            );
        } else {
            let angle = if dir[0] < -0.5 {
                180
            } else if dir[1] < -0.5 {
                90
            } else if dir[1] > 0.5 {
                270
            } else {
                0
            };
            let just = if angle == 180 || angle == 270 {
                "right bottom"
            } else {
                "left bottom"
            };
            let _ = writeln!(o, "  (label {} (at {} {angle}) (fields_autoplaced) (effects (font (size 1.27 1.27)) (justify {just})) (uuid {}))", q(&l.net), xy(l.at), uuid(&c.name, &format!("lbl:{}", l.id)));
        }
    }
    // Symbols.
    for p in &c.parts {
        let Some(s) = &p.sch else { continue };
        let d = p.def();
        let u = uuid(&c.name, &format!("sym:{}", p.reference));
        let b = d.symbol.bbox;
        let refat = [s.x + b[2] + 1.27, s.y - b[3] + 1.27];
        let _ = writeln!(
            o,
            "  (symbol (lib_id {}) (at {} {}) (unit 1) (in_bom yes) (on_board yes) (dnp no)",
            q(&d.symbol.kicad),
            xy([s.x, s.y]),
            s.rot
        );
        let _ = writeln!(o, "    (uuid {u})");
        let _ = writeln!(o, "    (property \"Reference\" {} (at {} 0) (effects (font (size 1.27 1.27)) (justify left)))", q(&p.reference), xy(refat));
        let _ = writeln!(o, "    (property \"Value\" {} (at {} 0) (effects (font (size 1.27 1.27)) (justify left)))", q(&p.value), xy([refat[0], refat[1] + 2.54]));
        let _ = writeln!(
            o,
            "    (property \"Footprint\" {} (at {} 0) (effects (font (size 1.27 1.27)) hide))",
            q(&d.footprint.kicad),
            xy([s.x, s.y])
        );
        let _ = writeln!(
            o,
            "    (property \"Datasheet\" \"~\" (at {} 0) (effects (font (size 1.27 1.27)) hide))",
            xy([s.x, s.y])
        );
        let _ = writeln!(
            o,
            "    (property \"Origin\" {} (at {} 0) (effects (font (size 1.27 1.27)) hide))",
            q(&p.origin.label()),
            xy([s.x, s.y])
        );
        let pads: BTreeSet<&str> = d.symbol.pins.iter().map(|x| x.pad.as_str()).collect();
        for pad in pads {
            let _ = writeln!(
                o,
                "    (pin {} (uuid {}))",
                q(pad),
                uuid(&c.name, &format!("pin:{}:{pad}", p.reference))
            );
        }
        let _ = writeln!(
            o,
            "    (instances (project {} (path \"/{root}\" (reference {}) (unit 1))))\n  )",
            q(&c.name),
            q(&p.reference)
        );
    }
    o.push_str(&pwr_syms);
    o.push_str("  (sheet_instances (path \"/\" (page \"1\")))\n)\n");
    o
}

fn layers_of(d: &crate::place::WorldPad, smd: bool) -> &'static str {
    if smd {
        "\"F.Cu\" \"F.Paste\" \"F.Mask\""
    } else {
        let _ = d;
        "\"*.Cu\" \"*.Mask\""
    }
}

pub fn kicad_pcb(c: &Circuit) -> String {
    let n = c.netlist();
    let nets = crate::pcb::pad_nets(c, &n);
    let mut names: Vec<String> = n.nets.iter().map(|x| x.name.clone()).collect();
    for t in &c.pcb.traces {
        if !t.net.is_empty() && !names.contains(&t.net) {
            names.push(t.net.clone());
        }
    }
    let code: BTreeMap<&str, usize> = names
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), i + 1))
        .collect();
    let mut o = String::new();
    let r = &c.pcb.rules;
    let _ = writeln!(o, "(kicad_pcb (version 20221018) (generator mn_circuit)\n  (general (thickness 1.6))\n  (paper \"A4\")\n  (title_block (title {}) (comment 1 \"Made with Maker's Notebook (mn-circuit)\"))", q(&c.name));
    o.push_str("  (layers\n    (0 \"F.Cu\" signal)\n    (31 \"B.Cu\" signal)\n    (32 \"B.Adhes\" user \"B.Adhesive\")\n    (33 \"F.Adhes\" user \"F.Adhesive\")\n    (34 \"B.Paste\" user)\n    (35 \"F.Paste\" user)\n    (36 \"B.SilkS\" user \"B.Silkscreen\")\n    (37 \"F.SilkS\" user \"F.Silkscreen\")\n    (38 \"B.Mask\" user)\n    (39 \"F.Mask\" user)\n    (40 \"Dwgs.User\" user \"User.Drawings\")\n    (41 \"Cmts.User\" user \"User.Comments\")\n    (44 \"Edge.Cuts\" user)\n    (45 \"Margin\" user)\n    (46 \"B.CrtYd\" user \"B.Courtyard\")\n    (47 \"F.CrtYd\" user \"F.Courtyard\")\n    (48 \"B.Fab\" user)\n    (49 \"F.Fab\" user)\n  )\n");
    let _ = writeln!(
        o,
        "  (setup\n    (pad_to_mask_clearance {})\n  )",
        num(r.mask_expansion)
    );
    o.push_str("  (net 0 \"\")\n");
    for (i, nm) in names.iter().enumerate() {
        let _ = writeln!(o, "  (net {} {})", i + 1, q(nm));
    }
    for p in &c.parts {
        let Some(pl) = &p.pcb else { continue };
        let d = p.def();
        let fp = &d.footprint;
        let u = uuid(&c.name, &format!("fp:{}", p.reference));
        let su = uuid(&c.name, &format!("sym:{}", p.reference));
        let rot = num(pl.rot);
        let _ = writeln!(
            o,
            "  (footprint {} (layer \"F.Cu\")\n    (tstamp {u})\n    (at {} {rot})",
            q(&fp.kicad),
            xy([pl.x, pl.y])
        );
        let _ = writeln!(
            o,
            "    (path \"/{su}\")\n    (attr {})",
            if fp.smd { "smd" } else { "through_hole" }
        );
        let k = fp.courtyard;
        let _ = writeln!(o, "    (fp_text reference {} (at {} {rot}) (layer \"F.SilkS\") (effects (font (size 1 1) (thickness 0.15))) (tstamp {}))", q(&p.reference), xy([(k[0] + k[2]) / 2.0, k[1] - 1.0]), uuid(&c.name, &format!("fpr:{}", p.reference)));
        let _ = writeln!(o, "    (fp_text value {} (at {} {rot}) (layer \"F.Fab\") (effects (font (size 1 1) (thickness 0.15))) (tstamp {}))", q(&p.value), xy([(k[0] + k[2]) / 2.0, k[3] + 1.0]), uuid(&c.name, &format!("fpv:{}", p.reference)));
        for (i, s) in fp.silk.iter().enumerate() {
            if let Prim::Rect { a, b, w, .. } = s {
                let _ = writeln!(o, "    (fp_rect (start {}) (end {}) (stroke (width {}) (type solid)) (fill none) (layer \"F.SilkS\") (tstamp {}))", xy(*a), xy(*b), num(*w), uuid(&c.name, &format!("fps:{}:{i}", p.reference)));
            }
        }
        let _ = writeln!(o, "    (fp_rect (start {}) (end {}) (stroke (width 0.05) (type solid)) (fill none) (layer \"F.CrtYd\") (tstamp {}))", xy([k[0], k[1]]), xy([k[2], k[3]]), uuid(&c.name, &format!("fpc:{}", p.reference)));
        for (i, pad) in fp.pads.iter().enumerate() {
            let shape = match pad.shape {
                PadShape::Circle => "circle",
                PadShape::Rect => "rect",
                PadShape::Oval => "oval",
                PadShape::RoundRect => "roundrect",
            };
            let kind = if pad.drill.is_some() {
                if pad.num.is_empty() {
                    "np_thru_hole"
                } else {
                    "thru_hole"
                }
            } else {
                "smd"
            };
            let net = nets
                .get(&(p.reference.clone(), pad.num.clone()))
                .map(|nm| format!(" (net {} {})", code[nm.as_str()], q(nm)))
                .unwrap_or_default();
            let drill = pad
                .drill
                .map(|d| format!(" (drill {})", num(d)))
                .unwrap_or_default();
            let rr = if pad.shape == PadShape::RoundRect {
                " (roundrect_rratio 0.25)"
            } else {
                ""
            };
            let wp = crate::place::WorldPad {
                part: String::new(),
                pad: pad.num.clone(),
                at: pad.at,
                shape: pad.shape,
                size: pad.size,
                rot: 0.0,
                drill: pad.drill,
                layers: vec![Layer::Top],
            };
            let layers = if kind == "np_thru_hole" {
                "\"*.Cu\" \"*.Mask\""
            } else {
                layers_of(&wp, pad.drill.is_none())
            };
            let _ = writeln!(o, "    (pad {} {kind} {shape} (at {} {}) (size {}){drill} (layers {layers}){rr}{net} (tstamp {}))", q(&pad.num), xy(pad.at), num(pl.rot + pad.rot), xy(pad.size), uuid(&c.name, &format!("pad:{}:{i}", p.reference)));
        }
        o.push_str("  )\n");
    }
    if let Some(b) = &c.pcb.board {
        let _ = writeln!(o, "  (gr_rect (start 0 0) (end {}) (stroke (width 0.1) (type default)) (fill none) (layer \"Edge.Cuts\") (tstamp {}))", xy([b.w, b.h]), uuid(&c.name, "edge"));
    }
    for t in &c.pcb.traces {
        let net = code.get(t.net.as_str()).copied().unwrap_or(0);
        for (i, s) in t.pts.windows(2).enumerate() {
            let _ = writeln!(
                o,
                "  (segment (start {}) (end {}) (width {}) (layer {}) (net {net}) (tstamp {}))",
                xy(s[0]),
                xy(s[1]),
                num(t.w),
                q(t.layer.kicad()),
                uuid(&c.name, &format!("seg:{}:{i}", t.id))
            );
        }
    }
    for v in &c.pcb.vias {
        let net = code.get(v.net.as_str()).copied().unwrap_or(0);
        let _ = writeln!(o, "  (via (at {}) (size {}) (drill {}) (layers \"F.Cu\" \"B.Cu\") (net {net}) (tstamp {}))", xy(v.at), num(v.d), num(v.drill), uuid(&c.name, &format!("via:{}", v.id)));
    }
    if let Some(b) = &c.pcb.board {
        for z in &c.pcb.pours {
            let net = code.get(z.net.as_str()).copied().unwrap_or(0);
            let m = r.edge_clearance;
            let _ = writeln!(
                o,
                "  (zone (net {net}) (net_name {}) (layer {}) (tstamp {}) (hatch edge 0.508)\n    (connect_pads (clearance {}))\n    (min_thickness 0.25) (filled_areas_thickness no)\n    (fill yes (thermal_gap 0.5) (thermal_bridge_width 0.5))\n    (polygon (pts (xy {}) (xy {}) (xy {}) (xy {})))\n  )",
                q(&z.net),
                q(z.layer.kicad()),
                uuid(&c.name, &format!("zone:{}", z.id)),
                num(r.clearance),
                xy([m, m]),
                xy([b.w - m, m]),
                xy([b.w - m, b.h - m]),
                xy([m, b.h - m])
            );
        }
    }
    o.push_str(")\n");
    o
}

pub fn kicad_netlist(c: &Circuit) -> String {
    let n = c.netlist();
    let mut o = String::new();
    let _ = writeln!(
        o,
        "(export (version \"E\")\n  (design (source {}) (tool \"mn-circuit\"))\n  (components",
        q(&format!("{}.kicad_sch", c.name))
    );
    for p in &c.parts {
        let d = p.def();
        let (lib, part) = d
            .symbol
            .kicad
            .split_once(':')
            .unwrap_or(("mn", &d.symbol.kicad));
        let _ = writeln!(o, "    (comp (ref {}) (value {}) (footprint {}) (libsource (lib {}) (part {}) (description {})) (sheetpath (names \"/\") (tstamps \"/\")) (tstamps {}))", q(&p.reference), q(&p.value), q(&d.footprint.kicad), q(lib), q(part), q(&d.name), q(&uuid(&c.name, &format!("sym:{}", p.reference))));
    }
    o.push_str("  )\n  (nets\n");
    for (i, net) in n.nets.iter().enumerate() {
        let _ = write!(o, "    (net (code \"{}\") (name {})", i + 1, q(&net.name));
        let mut seen = BTreeSet::new();
        for r in &net.pins {
            let Some(pad) = c.pad_of(r) else { continue };
            if !seen.insert((r.part.clone(), pad.clone())) {
                continue;
            }
            let d = c.part(&r.part).unwrap().def().pin(&r.pin).unwrap();
            let _ = write!(
                o,
                "\n      (node (ref {}) (pin {}) (pinfunction {}) (pintype {}))",
                q(&r.part),
                q(&pad),
                q(&d.name),
                q(d.kind.kicad())
            );
        }
        o.push_str(")\n");
    }
    o.push_str("  )\n)\n");
    o
}
