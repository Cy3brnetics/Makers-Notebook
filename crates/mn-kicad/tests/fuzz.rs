//! Mutation fuzzing (see crates/mn-fuzz): the parsers must not panic,
//! hang or blow up on malformed input. `MN_FUZZ_ITERS` raises the count.

use mn_fuzz::Fuzz;


const SCH: &str = r#"(kicad_sch (version 20231120) (generator "eeschema") (uuid "a1")
  (paper "A4")
  (lib_symbols (symbol "Device:R" (property "Reference" "R" (at 0 0 0)) (pin passive line (at 0 3.81 270) (length 1.27) (name "~") (number "1"))))
  (symbol (lib_id "Device:R") (at 100 50 0) (unit 1) (uuid "b2")
    (property "Reference" "R1" (at 102 49 0)) (property "Value" "10k" (at 102 51 0)) (property "Footprint" "Resistor_SMD:R_0603" (at 0 0 0)))
  (wire (pts (xy 100 46.19) (xy 100 40)) (stroke (width 0) (type default)) (uuid "c3"))
  (label "VCC" (at 100 40 0) (uuid "d4")))"#;
const PCB: &str = r#"(kicad_pcb (version 20240108) (generator "pcbnew")
  (general (thickness 1.6)) (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (44 "Edge.Cuts" user))
  (net 0 "") (net 1 "VCC")
  (footprint "Resistor_SMD:R_0603" (layer "F.Cu") (uuid "e5") (at 100 50 90)
    (property "Reference" "R1" (at 0 -1.5 90) (layer "F.SilkS")) (property "Value" "10k" (at 0 1.5 90) (layer "F.Fab"))
    (pad "1" smd roundrect (at -0.8 0 90) (size 0.9 0.95) (layers "F.Cu" "F.Paste" "F.Mask") (net 1 "VCC")))
  (segment (start 100 49) (end 110 49) (width 0.25) (layer "F.Cu") (net 1) (uuid "f6"))
  (gr_line (start 90 40) (end 120 40) (stroke (width 0.1) (type default)) (layer "Edge.Cuts") (uuid "g7")))"#;
const DICT: &[&str] = &["(", ")", "\"", "(at ", "(xy ", "(pts ", "(net ", "(pad ", "(symbol ", "(footprint ", "(property ", "(layer ", "\\", "1e308", "-0", "nan", "99999999999999999999"];

#[test]
fn fuzz_schematic() {
    Fuzz::new("kicad_sch").seed(SCH).dict(DICT).run(|b| { let _ = mn_kicad::parse_file("x.kicad_sch", b); });
}

#[test]
fn fuzz_board() {
    Fuzz::new("kicad_pcb").seed(PCB).dict(DICT).run(|b| { let _ = mn_kicad::parse_file("x.kicad_pcb", b); });
}

#[test]
fn fuzz_deep_nesting() {
    // A stack-overflow probe: deeply nested lists must be refused, not crash.
    let deep = "(".repeat(200_000);
    let _ = mn_kicad::parse_file("x.kicad_pcb", deep.as_bytes());
    let deep2 = format!("(kicad_sch {}{})", "(a ".repeat(100_000), ")".repeat(100_000));
    let _ = mn_kicad::parse_file("x.kicad_sch", deep2.as_bytes());
}
