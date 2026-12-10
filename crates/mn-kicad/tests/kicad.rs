use mn_kicad::*;

fn load(name: &str) -> Doc {
    let p = format!("{}/../../tests/fixtures/kicad/{name}", env!("CARGO_MANIFEST_DIR"));
    parse_file(name, &std::fs::read(p).unwrap()).unwrap()
}

fn count(doc: &Doc, k: Kind) -> usize {
    doc.items.iter().filter(|i| i.kind == k).count()
}

#[test]
fn pcb_model() {
    let d = load("board_v1.kicad_pcb");
    assert_eq!(count(&d, Kind::Footprint), 4);
    assert_eq!(count(&d, Kind::Track), 4); // 3 segments + 1 arc
    assert_eq!(count(&d, Kind::Via), 1);
    assert_eq!(count(&d, Kind::Zone), 1);
    assert_eq!(count(&d, Kind::Graphic), 1);
    let r2 = d.items.iter().find(|i| i.key == "R2").unwrap();
    assert_eq!(r2.value, "4k7");
    assert_eq!(r2.at, (130.0, 80.0));
    assert_eq!(r2.rot, 90.0);
    assert_eq!(r2.layer, "F.Cu");
    assert!(d.layers().contains(&"Edge.Cuts".to_string()));
    // Pads of the rotated R2 are stacked vertically around its origin.
    let pads: Vec<_> = r2.shapes.iter().filter(|s| s.layer == "F.Cu").collect();
    assert_eq!(pads.len(), 2);
    let ys: Vec<f64> = pads.iter().map(|s| s.prim.points().iter().map(|p| p.1).sum::<f64>() / 4.0).collect();
    assert!((ys[0] - ys[1]).abs() > 1.5);
}

#[test]
fn pcb_diff_by_reference() {
    let s = diff(&load("board_v1.kicad_pcb"), &load("board_v2.kicad_pcb"));
    assert!(!s.identical);
    let find = |k: &str| s.changes.iter().find(|c| c.key == k).unwrap_or_else(|| panic!("no change for {k}"));
    assert!(s.changes.iter().all(|c| c.key != "R1"), "R1 is untouched");
    let r2 = find("R2");
    assert_eq!(r2.status, Status::Modified);
    assert!(r2.detail.contains("moved 5.00 mm") && r2.detail.contains("rotated 90° → 0°"), "{}", r2.detail);
    assert!(find("C1").detail.contains("value 100nF → 220nF"));
    assert_eq!(find("C2").status, Status::Removed);
    assert_eq!(find("U9").status, Status::Added);
    let fp = &s.stats["footprint"];
    assert_eq!((fp.added, fp.removed, fp.changed), (1, 1, 2));
    // t2 shortened (1 removed + 1 added), t4 added, arc removed.
    let tr = &s.stats["track"];
    assert_eq!((tr.added, tr.removed), (2, 2));
    assert!(!s.stats.contains_key("via") && !s.stats.contains_key("zone"));
    let c2 = find("C2");
    assert_eq!((c2.x, c2.y), (130.0, 90.0));
}

#[test]
fn schematic_model_and_diff() {
    let d = load("sheet_v1.kicad_sch");
    assert_eq!(count(&d, Kind::Symbol), 3);
    assert_eq!(count(&d, Kind::Wire), 4);
    assert_eq!(count(&d, Kind::Junction), 1);
    assert_eq!(count(&d, Kind::Label), 1);
    assert_eq!(count(&d, Kind::Sheet), 1);
    let r1 = d.items.iter().find(|i| i.key == "R1").unwrap();
    assert_eq!((r1.lib.as_str(), r1.value.as_str(), r1.at), ("Device:R", "10k", (100.0, 60.0)));
    assert!(r1.shapes.len() >= 3, "body and pins come from lib_symbols");

    let s = diff(&d, &load("sheet_v2.kicad_sch"));
    let find = |k: &str| s.changes.iter().find(|c| c.key == k).unwrap();
    assert!(find("R1").detail.contains("value 10k → 22k"));
    let r2 = find("R2");
    assert!(r2.detail.contains("moved 10.00 mm") && r2.detail.contains("rotated 0° → 90°"));
    assert_eq!(find("C2").status, Status::Added);
    assert!(s.changes.iter().all(|c| c.key != "C1" && c.key != "Power"));
    let w = &s.stats["wire"];
    assert_eq!((w.added, w.removed), (1, 2)); // w2 lengthened, w3 gone
}

#[test]
fn duplicate_and_unannotated_references_fall_back_to_uuid() {
    let src = r#"(kicad_sch (version 20231120)
      (symbol (lib_id "Device:R") (at 0 0 0) (uuid "u1") (property "Reference" "R?" (at 0 0 0)) (property "Value" "1k" (at 0 0 0)))
      (symbol (lib_id "Device:R") (at 5 0 0) (uuid "u2") (property "Reference" "R?" (at 0 0 0)) (property "Value" "1k" (at 0 0 0))))"#;
    let d = parse_file("x.kicad_sch", src.as_bytes()).unwrap();
    assert_eq!(d.items[0].key, "R? [u1]");
    assert_eq!(d.items[1].key, "R? [u2]");
    let s = diff(&d, &d);
    assert!(s.identical);
}

#[test]
fn svg_overlay_colours_and_layer_filter() {
    let (a, b) = (load("board_v1.kicad_pcb"), load("board_v2.kicad_pcb"));
    let r = render_diff(&a, &b, &RenderOpts::default());
    assert!(r.svg.starts_with("<svg") && r.svg.ends_with("</svg>"));
    for c in ["#6b7280", "#ef4444", "#22c55e", "#f59e0b"] {
        assert!(r.svg.contains(&format!("fill=\"{c}\"")), "missing {c}");
    }
    assert!(r.svg.contains(">C2</text>") && r.svg.contains(">U9</text>"));
    assert!(r.bounds[0] < 110.0 && r.bounds[2] > 150.0);
    let edge = render_diff(&a, &b, &RenderOpts { layers: vec!["Edge.Cuts".into()], ..Default::default() });
    assert!(edge.svg.len() < r.svg.len() / 2);
    assert!(!edge.svg.contains("#22c55e"), "filtered layers drop the added parts");
    let plain = render_doc(&b, &RenderOpts::default());
    assert!(plain.svg.contains("#d04848") && plain.svg.contains("#4d84d0"));
}

#[test]
fn rejects_wrong_files() {
    assert!(parse_file("a.kicad_pcb", b"(kicad_sch)").is_err());
    assert!(parse_file("a.kicad_sch", b"(kicad_pcb)").is_err());
    assert!(parse_file("a.txt", b"()").is_err());
    assert!(parse_file("a.kicad_pcb", b"(kicad_pcb (footprint").is_err());
}

#[test]
fn legacy_kicad6_fp_text_and_tstamp() {
    let src = r#"(kicad_pcb (version 20211014)
      (footprint "R:R_0603" (layer "B.Cu") (tstamp abc) (at 10 10 180)
        (fp_text reference "R7" (at 0 0) (layer "B.SilkS") (effects (font (size 1 1))))
        (fp_text value "1k" (at 0 0) (layer "B.Fab") (effects (font (size 1 1))))
        (pad "1" smd rect (at -0.8 0 180) (size 0.8 0.9) (layers "B.Cu" "B.Mask")))
      (gr_circle (center 5 5) (end 5 8) (layer "Edge.Cuts") (width 0.1) (tstamp 1)))"#;
    let d = parse_file("o.kicad_pcb", src.as_bytes()).unwrap();
    let f = &d.items[0];
    assert_eq!((f.key.as_str(), f.value.as_str(), f.layer.as_str(), f.uuid.as_str()), ("R7", "1k", "B.Cu", "abc"));
    assert_eq!(f.shapes[0].layer, "B.Cu");
    assert!(matches!(d.items[1].shapes[0].prim, Prim::Circle { r, .. } if (r - 3.0).abs() < 1e-9));
}

#[test]
fn identical_files_have_no_changes() {
    let a = load("board_v1.kicad_pcb");
    let s = diff(&a, &a);
    assert!(s.identical && s.changes.is_empty());
}

#[test]
fn pcb_annotations_and_saved_zone_fill_follow_layers() {
    let board = br#"(kicad_pcb
      (gr_text "A&B" (at 2 3 45) (layer "F.SilkS") (effects (font (size 1 1)) (justify mirror left)))
      (footprint "R" (layer "F.Cu") (at 10 10 90)
        (property "Reference" "R1" (at 2 0 90) (layer "F.Fab"))
        (fp_text value "hidden" (at 0 0) (layer "F.Fab") hide))
      (dimension (type aligned) (layer "Dwgs.User") (pts (xy 0 0) (xy 10 0)) (height 2)
        (gr_text "10 mm" (at 5 2)) (style (thickness 0.2) (arrow_length 1)))
      (zone (layers "F.Cu" "B.Cu") (polygon (pts (xy 0 0) (xy 9 0) (xy 0 9)))
        (filled_polygon (layer "B.Cu") (pts (xy 1 1) (xy 7 1) (xy 1 7)))))"#;
    let doc = parse_file("annotations.kicad_pcb", board).unwrap();
    let render = |layer: &str| render_doc(&doc, &RenderOpts { layers: vec![layer.into()], ..Default::default() }).svg;
    assert!(render("F.SilkS").contains("A&amp;B"));
    assert!(render("F.Fab").contains("translate(10 8)"));
    assert!(!render("F.Fab").contains("hidden"));
    assert!(render("Dwgs.User").contains("M0 2L10 2"));
    assert!(render("Dwgs.User").contains(">10 mm</text>"));
    assert!(render("B.Cu").contains("M1 1L7 1L1 7Z"));
    assert!(!render("F.Cu").contains("fill-opacity"));
}
