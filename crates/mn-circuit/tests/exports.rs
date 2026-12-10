//! Exports: KiCad round trips, Gerber/Excellon syntax, Specctra, BOM, pick
//! and place, wiring notes and SVG snapshots (written before the exporters).

use mn_circuit::{export, Circuit, Origin, View};
use serde_json::json;

fn board() -> Circuit {
    let me = Origin::manual("you");
    let mut c = Circuit::new("regulator");
    for (part, r, v) in [
        ("lm7805", "U1", ""),
        ("capacitor-electrolytic", "C1", "10u"),
        ("capacitor-ceramic", "C2", "100n"),
        ("led-3mm", "D1", "green"),
        ("resistor", "R1", "1k"),
        ("jst-ph-2", "J1", ""),
        ("ams1117-3v3", "U2", ""),
    ] {
        c.apply_json(json!({"op": "place_part", "part": part, "ref": r, "value": if v.is_empty() { None } else { Some(v) }}), &me).unwrap();
    }
    for (a, b) in [
        ("J1.1", "U1.IN"),
        ("J1.2", "U1.GND"),
        ("U1.IN", "C1.1"),
        ("C1.2", "U1.GND"),
        ("U1.OUT", "C2.1"),
        ("C2.2", "U1.GND"),
        ("U1.OUT", "R1.1"),
        ("R1.2", "D1.A"),
        ("D1.K", "U1.GND"),
        ("U1.OUT", "U2.VI"),
        ("U2.GND", "U1.GND"),
    ] {
        c.apply_json(json!({"op": "connect", "a": a, "b": b}), &me)
            .unwrap();
    }
    c.apply_json(
        json!({"op": "set_label", "pin": "U1.OUT", "name": "5V"}),
        &me,
    )
    .unwrap();
    c.apply_json(json!({"op": "autoplace", "view": "schematic"}), &me)
        .unwrap();
    c.apply_json(json!({"op": "autoroute", "view": "schematic"}), &me)
        .unwrap();
    c.apply_json(json!({"op": "convert_to_pcb", "w": 50, "h": 40}), &me)
        .unwrap();
    c.apply_json(json!({"op": "autoroute", "view": "pcb"}), &me)
        .unwrap();
    c
}

#[test]
fn kicad_schematic_round_trips_with_wires_on_pins() {
    let c = board();
    let text = export::kicad_sch(&c);
    assert!(text.starts_with("(kicad_sch (version 20230121)"));
    let doc = mn_kicad::parse_file("x.kicad_sch", text.as_bytes()).unwrap();
    let syms: Vec<_> = doc
        .items
        .iter()
        .filter(|i| i.kind == mn_kicad::Kind::Symbol)
        .collect();
    assert!(syms
        .iter()
        .any(|s| s.key == "U1" && s.lib == "Regulator_Linear:L7805"));
    assert!(
        syms.iter().any(|s| s.key.starts_with("#PWR")),
        "power symbols for GND/5V"
    );
    // Every wire end sits on a pin end or on another wire end (KiCad connects by coordinates).
    let mut pin_ends = Vec::new();
    for s in &syms {
        for sh in &s.shapes {
            if let mn_kicad::Prim::Line { a, .. } = sh.prim {
                pin_ends.push(a);
            }
        }
    }
    let wires: Vec<_> = doc
        .items
        .iter()
        .filter(|i| i.kind == mn_kicad::Kind::Wire)
        .collect();
    assert!(!wires.is_empty());
    let mut ends = Vec::new();
    for w in &wires {
        if let mn_kicad::Prim::Line { a, b, .. } = w.shapes[0].prim {
            ends.push(a);
            ends.push(b);
        }
    }
    let near = |p: (f64, f64), q: (f64, f64)| (p.0 - q.0).abs() < 1e-3 && (p.1 - q.1).abs() < 1e-3;
    for e in &ends {
        let on_pin = pin_ends.iter().any(|p| near(*p, *e));
        let shared = ends.iter().filter(|o| near(**o, *e)).count() > 1;
        let on_label = doc
            .items
            .iter()
            .any(|i| i.kind == mn_kicad::Kind::Label && near(i.at, *e));
        assert!(on_pin || shared || on_label, "dangling wire end {e:?}");
    }
    assert!(
        doc.items
            .iter()
            .any(|i| i.kind == mn_kicad::Kind::Label && i.value == "5V")
            || syms.iter().any(|s| s.value == "5V")
    );
}

#[test]
fn kicad_pcb_round_trips_with_nets_on_pads_and_tracks() {
    let c = board();
    let text = export::kicad_pcb(&c);
    let doc = mn_kicad::parse_file("x.kicad_pcb", text.as_bytes()).unwrap();
    let fp = doc.items.iter().find(|i| i.key == "U2").unwrap();
    assert_eq!(fp.lib, "Package_TO_SOT_SMD:SOT-223-3_TabPin2");
    assert!(fp.nets.contains(&"GND".to_string()));
    let tracks = doc
        .items
        .iter()
        .filter(|i| i.kind == mn_kicad::Kind::Track)
        .count();
    let segs: usize = c.pcb.traces.iter().map(|t| t.pts.len() - 1).sum();
    assert_eq!(tracks, segs);
    assert_eq!(
        doc.items
            .iter()
            .filter(|i| i.kind == mn_kicad::Kind::Via)
            .count(),
        c.pcb.vias.len()
    );
    let edge = doc
        .items
        .iter()
        .filter(|i| i.kind == mn_kicad::Kind::Graphic && i.layer == "Edge.Cuts")
        .count();
    assert!(edge >= 1);
    // Footprints link to their schematic symbols.
    let sch = export::kicad_sch(&c);
    let path_uuid = text
        .split("(path \"/")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_string();
    assert!(sch.contains(&path_uuid));
}

#[test]
fn netlist_export_round_trips_through_the_importer() {
    let c = board();
    let net = export::kicad_netlist(&c);
    let imported = mn_circuit::import::kicad_netlist(&net).unwrap();
    let mine = c.netlist();
    for n in &mine.nets {
        let other = imported
            .nets
            .iter()
            .find(|x| x.name == n.name)
            .unwrap_or_else(|| panic!("net {}", n.name));
        let a: Vec<String> = n
            .pins
            .iter()
            .map(|p| format!("{}.{}", p.part, c.pad_of(p).unwrap()))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        assert_eq!(a, other.nodes, "{}", n.name);
    }
    assert_eq!(imported.components.len(), c.parts.len());
}

#[test]
fn gerbers_and_drill_are_well_formed() {
    let c = board();
    let files = export::gerbers(&c);
    for (name, body) in &files {
        if name.ends_with(".drl") {
            assert!(body.starts_with("M48"), "{name}");
            assert!(body.contains("METRIC"));
            assert!(body.trim_end().ends_with("M30"));
            let hits = body.lines().filter(|l| l.starts_with('X')).count();
            let tht: usize = c
                .parts
                .iter()
                .map(|p| c.pads_world(p).iter().filter(|d| d.drill.is_some()).count())
                .sum();
            assert_eq!(hits, tht + c.pcb.vias.len(), "one hit per hole");
            continue;
        }
        assert!(body.contains("%FSLAX46Y46*%"), "{name}");
        assert!(body.contains("%MOMM*%"));
        assert!(body.trim_end().ends_with("M02*"), "{name}");
        // Every aperture used is defined first.
        let mut defined = std::collections::BTreeSet::new();
        for line in body.lines() {
            if let Some(rest) = line.strip_prefix("%ADD") {
                defined.insert(
                    rest.chars()
                        .take_while(|c| c.is_ascii_digit())
                        .collect::<String>(),
                );
            } else if let Some(rest) = line.strip_prefix('D') {
                let d: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                if d.parse::<u32>().map(|n| n >= 10).unwrap_or(false) {
                    assert!(defined.contains(&d), "{name}: D{d} used before %ADD");
                }
            }
        }
    }
    let paste = files
        .iter()
        .find(|(n, _)| n.ends_with("-F_Paste.gtp"))
        .expect("paste layer for the SMD regulator");
    assert!(
        paste.1.lines().filter(|l| l.ends_with("D03*")).count() >= 4,
        "SOT-223 pads flashed"
    );
}

#[test]
fn specctra_dsn_lists_every_net_and_component() {
    let c = board();
    let dsn = export::specctra_dsn(&c);
    let root = mn_kicad::sexpr::parse(&dsn).unwrap();
    assert_eq!(root.head(), Some("pcb"));
    let nets = root.find("network").unwrap().find_all("net").count();
    assert_eq!(nets, c.netlist().nets.len());
    assert!(root.find("structure").unwrap().find("boundary").is_some());
    assert_eq!(
        root.find("placement")
            .unwrap()
            .find_all("component")
            .map(|c| c.find_all("place").count())
            .sum::<usize>(),
        c.parts.len()
    );
}

#[test]
fn bom_pnp_wiring_and_snapshots() {
    let c = board();
    let csv = export::bom_csv(&c);
    let head = csv.lines().next().unwrap();
    assert!(head.starts_with("sku,qty,ref"), "{head}");
    assert!(csv.contains("\"C1\"") || csv.contains(",C1,"));
    let md = export::bom_markdown(&c);
    assert!(
        md.lines()
            .any(|l| l.starts_with("- @part-sku(") && l.contains("R1")),
        "{md}"
    );
    let pnp = export::pick_and_place_csv(&c);
    assert!(pnp.starts_with("Designator,Val,Package,Mid X,Mid Y,Rotation,Layer"));
    assert_eq!(pnp.lines().count(), 1 + c.parts.len());

    let mut bb = Circuit::new("wires");
    let me = Origin::manual("you");
    bb.apply_json(json!({"op": "add_breadboard", "kind": "half"}), &me)
        .unwrap();
    bb.apply_json(
        json!({"op": "place_part", "part": "led-5mm", "ref": "D1", "at": "bb1:e10"}),
        &me,
    )
    .unwrap();
    bb.apply_json(json!({"op": "add_wire", "view": "breadboard", "from": "bb1:a10", "to": "bb1:tn12", "color": "black"}), &me).unwrap();
    let w = export::wiring_markdown(&bb);
    assert!(w.starts_with("```wiring\n"), "{w}");
    assert!(
        w.contains("D1 K (a10) -> GND rail (tn12) : black") || w.contains("-> "),
        "{w}"
    );

    for v in [View::Breadboard, View::Schematic, View::Pcb] {
        let svg = export::svg(&c, v);
        assert!(
            svg.starts_with("<svg") && svg.trim_end().ends_with("</svg>"),
            "{v:?}"
        );
    }
    let png = export::png(&c, View::Pcb, 4.0);
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
}
