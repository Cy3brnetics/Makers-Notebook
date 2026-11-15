//! Cross-probing and BOM (§3.16.3): parts with their bounding boxes and nets
//! (so a click in the schematic can light up the footprint and its tracks on
//! the board, and back), track geometry by net, and a grouped BOM from the
//! schematic's symbols.

use crate::model::{Doc, Kind, Prim};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Part {
    /// Reference without the unit suffix ("U1", not "U1:2").
    pub reference: String,
    pub value: String,
    pub lib: String,
    pub footprint: String,
    /// x0, y0, x1, y1 in mm.
    pub bbox: [f64; 4],
    pub nets: Vec<String>,
}

/// A copper polyline on one net (tracks and arcs as points, vias as one point).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Copper {
    pub net: String,
    pub pts: Vec<(f64, f64)>,
    pub w: f64,
}

/// Strip a multi-unit suffix and any "[uuid]" disambiguation from an item key.
pub fn base_ref(key: &str) -> &str {
    let k = key.split(" [").next().unwrap_or(key);
    k.split(':').next().unwrap_or(k)
}

fn is_power(reference: &str, lib: &str) -> bool {
    reference.starts_with('#') || lib.starts_with("power:")
}

/// Footprints (board) or symbols (schematic), power symbols left out.
pub fn parts(doc: &Doc) -> Vec<Part> {
    doc.items
        .iter()
        .filter(|i| matches!(i.kind, Kind::Footprint | Kind::Symbol))
        .filter(|i| !is_power(&i.key, &i.lib))
        .filter_map(|i| {
            Some(Part {
                reference: base_ref(&i.key).to_string(),
                value: i.value.clone(),
                lib: i.lib.clone(),
                footprint: if i.kind == Kind::Footprint { i.lib.clone() } else { i.props.get("Footprint").cloned().unwrap_or_default() },
                bbox: i.bbox()?,
                nets: i.nets.clone(),
            })
        })
        .collect()
}

/// Copper on named nets, for highlighting a part's nets on the board.
pub fn copper(doc: &Doc) -> Vec<Copper> {
    let mut out = Vec::new();
    for i in doc.items.iter().filter(|i| matches!(i.kind, Kind::Track | Kind::Via)) {
        let Some(net) = i.nets.first() else { continue };
        for s in &i.shapes {
            let (pts, w) = match &s.prim {
                Prim::Line { a, b, w } => (vec![*a, *b], *w),
                Prim::Arc { a, m, b, w } => (vec![*a, *m, *b], *w),
                Prim::Circle { c, r, .. } => (vec![*c], r * 2.0),
                _ => continue,
            };
            out.push(Copper { net: net.clone(), pts, w });
        }
    }
    out
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BomLine {
    pub references: Vec<String>,
    pub qty: usize,
    pub value: String,
    pub footprint: String,
    pub manufacturer: String,
    pub mpn: String,
    pub datasheet: String,
    pub dnp: bool,
}

/// Sort "R2" before "R10".
fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let split = |s: &str| {
        let i = s.find(|c: char| c.is_ascii_digit()).unwrap_or(s.len());
        (s[..i].to_string(), s[i..].parse::<u64>().unwrap_or(0), s.to_string())
    };
    split(a).cmp(&split(b))
}

fn prop<'a>(props: &'a BTreeMap<String, String>, names: &[&str]) -> &'a str {
    for (k, v) in props {
        if names.iter().any(|n| k.eq_ignore_ascii_case(n)) && !v.trim().is_empty() && v != "~" {
            return v;
        }
    }
    ""
}

/// Group schematic symbols into BOM lines by value, footprint, manufacturer
/// and part number. Skips power symbols and `in_bom no`; DNP parts get their
/// own lines marked `dnp`. Multi-unit parts count once.
/// BOM grouping key: (dnp, value, footprint, manufacturer, mpn).
type BomKey = (bool, String, String, String, String);

pub fn bom(doc: &Doc) -> Vec<BomLine> {
    let mut groups: BTreeMap<BomKey, (Vec<String>, String)> = BTreeMap::new();
    for i in doc.items.iter().filter(|i| i.kind == Kind::Symbol) {
        let r = base_ref(&i.key).to_string();
        if is_power(&r, &i.lib) || i.props.get("~in_bom").is_some_and(|v| v == "no") || r.contains('?') || r.is_empty() {
            continue;
        }
        let dnp = i.props.get("~dnp").is_some_and(|v| v == "yes") || prop(&i.props, &["DNP"]).eq_ignore_ascii_case("yes");
        let fp = prop(&i.props, &["Footprint"]).to_string();
        let mfr = prop(&i.props, &["Manufacturer", "MFR", "Mfr"]).to_string();
        let mpn = prop(&i.props, &["MPN", "Manufacturer_Part_Number", "Mfr Part #", "Part Number", "PN"]).to_string();
        let ds = prop(&i.props, &["Datasheet"]).to_string();
        let e = groups.entry((dnp, i.value.clone(), fp, mfr, mpn)).or_insert_with(|| (Vec::new(), ds));
        if !e.0.contains(&r) {
            e.0.push(r);
        }
    }
    let mut out: Vec<BomLine> = groups
        .into_iter()
        .map(|((dnp, value, footprint, manufacturer, mpn), (mut refs, datasheet))| {
            refs.sort_by(|a, b| natural(a, b));
            BomLine { qty: refs.len(), references: refs, value, footprint, manufacturer, mpn, datasheet, dnp }
        })
        .collect();
    out.sort_by(|a, b| a.dnp.cmp(&b.dnp).then_with(|| natural(&a.references[0], &b.references[0])));
    out
}

/// BOM as CSV (RFC 4180 quoting).
pub fn bom_csv(lines: &[BomLine]) -> String {
    let q = |s: &str| if s.contains([',', '"', '\n']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() };
    let mut out = String::from("References,Qty,Value,Footprint,Manufacturer,MPN,Datasheet,DNP\n");
    for l in lines {
        out.push_str(&format!("{},{},{},{},{},{},{},{}\n", q(&l.references.join(" ")), l.qty, q(&l.value), q(&l.footprint), q(&l.manufacturer), q(&l.mpn), q(&l.datasheet), if l.dnp { "yes" } else { "" }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCH: &str = r##"(kicad_sch (version 20231120) (generator eeschema)
  (lib_symbols)
  (symbol (lib_id "Device:R") (at 10 10 0) (unit 1) (in_bom yes) (uuid "a1")
    (property "Reference" "R10") (property "Value" "10k") (property "Footprint" "Resistor_SMD:R_0603") (property "MPN" "RC0603FR-0710KL"))
  (symbol (lib_id "Device:R") (at 20 10 0) (unit 1) (uuid "a2")
    (property "Reference" "R2") (property "Value" "10k") (property "Footprint" "Resistor_SMD:R_0603") (property "MPN" "RC0603FR-0710KL"))
  (symbol (lib_id "Device:R") (at 30 10 0) (unit 1) (dnp yes) (uuid "a3")
    (property "Reference" "R3") (property "Value" "10k") (property "Footprint" "Resistor_SMD:R_0603") (property "MPN" "RC0603FR-0710KL"))
  (symbol (lib_id "MCU:ATmega") (at 50 50 0) (unit 1) (uuid "u1a")
    (property "Reference" "U1") (property "Value" "ATmega328P") (property "Footprint" "Package_QFP:TQFP-32"))
  (symbol (lib_id "MCU:ATmega") (at 70 50 0) (unit 2) (uuid "u1b")
    (property "Reference" "U1") (property "Value" "ATmega328P") (property "Footprint" "Package_QFP:TQFP-32"))
  (symbol (lib_id "power:GND") (at 5 5 0) (unit 1) (uuid "p1") (property "Reference" "#PWR01") (property "Value" "GND"))
  (symbol (lib_id "Mech:Hole") (at 5 5 0) (unit 1) (in_bom no) (uuid "h1") (property "Reference" "H1") (property "Value" "M3"))
)"##;

    const PCB: &str = r#"(kicad_pcb (version 20240108) (generator pcbnew)
  (net 0 "") (net 1 "GND") (net 2 "VCC")
  (footprint "Resistor_SMD:R_0603" (layer "F.Cu") (at 10 10) (uuid "f1")
    (property "Reference" "R2") (property "Value" "10k")
    (pad "1" smd rect (at -0.8 0) (size 0.8 0.9) (layers "F.Cu") (net 1 "GND"))
    (pad "2" smd rect (at 0.8 0) (size 0.8 0.9) (layers "F.Cu") (net 2 "VCC")))
  (segment (start 10.8 10) (end 20 10) (width 0.25) (layer "F.Cu") (net 2) (uuid "s1"))
  (segment (start 9.2 10) (end 0 10) (width 0.25) (layer "F.Cu") (net "GND") (uuid "s2"))
  (via (at 20 10) (size 0.6) (layers "F.Cu" "B.Cu") (net 2) (uuid "v1"))
)"#;

    #[test]
    fn bom_groups_and_flags() {
        let doc = crate::parse_file("x.kicad_sch", SCH.as_bytes()).unwrap();
        let b = bom(&doc);
        assert_eq!(b.len(), 3, "{b:#?}");
        assert_eq!(b[0].references, ["R2", "R10"]);
        assert_eq!((b[0].qty, b[0].mpn.as_str(), b[0].dnp), (2, "RC0603FR-0710KL", false));
        assert_eq!((b[1].references.clone(), b[1].qty), (vec!["U1".to_string()], 1));
        assert!(b[2].dnp && b[2].references == ["R3"]);
        let csv = bom_csv(&b);
        assert!(csv.starts_with("References,Qty,Value"));
        assert!(csv.contains("R2 R10,2,10k,Resistor_SMD:R_0603,,RC0603FR-0710KL,,\n"), "{csv}");
        let ps = parts(&doc);
        assert!(ps.iter().all(|p| !p.reference.starts_with('#')));
        assert_eq!(ps.iter().filter(|p| p.reference == "U1").count(), 2);
    }

    #[test]
    fn pcb_parts_carry_nets_and_copper() {
        let doc = crate::parse_file("x.kicad_pcb", PCB.as_bytes()).unwrap();
        let ps = parts(&doc);
        assert_eq!(ps.len(), 1);
        assert_eq!(ps[0].reference, "R2");
        assert_eq!(ps[0].nets, ["GND", "VCC"]);
        let cu = copper(&doc);
        let nets: Vec<&str> = cu.iter().map(|c| c.net.as_str()).collect();
        assert_eq!(nets, ["VCC", "GND", "VCC"]);
        assert_eq!(base_ref("U1:2"), "U1");
        assert_eq!(base_ref("R? [abc]"), "R?");
    }
}
