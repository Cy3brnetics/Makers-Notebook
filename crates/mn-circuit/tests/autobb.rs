//! Auto breadboard from a netlist: from AI-style ops and from an imported
//! KiCad netlist.

use mn_circuit::{export, import, Circuit, Origin, View};
use serde_json::json;

#[test]
fn builds_an_ai_netlist_on_a_breadboard_with_power_colours() {
    let ai = Origin::ai("blade", "qwen3.5-9b");
    let mut c = Circuit::new("blink");
    for v in [
        json!({"op": "place_part", "part": "esp32-devkitc"}),
        json!({"op": "place_part", "part": "resistor", "value": "220"}),
        json!({"op": "place_part", "part": "led-5mm"}),
        json!({"op": "place_part", "part": "ssd1306-oled"}),
        json!({"op": "connect", "a": "U1.GPIO2", "b": "R1.1"}),
        json!({"op": "connect", "a": "R1.2", "b": "D1.A"}),
        json!({"op": "connect", "a": "D1.K", "b": "U1.GND"}),
        json!({"op": "connect", "a": "U2.VCC", "b": "U1.3V3"}),
        json!({"op": "connect", "a": "U2.GND", "b": "U1.GND"}),
        json!({"op": "connect", "a": "U2.SDA", "b": "U1.GPIO21"}),
        json!({"op": "connect", "a": "U2.SCL", "b": "U1.GPIO22"}),
        json!({"op": "auto_breadboard"}),
    ] {
        c.apply_json(v, &ai).unwrap();
    }
    let n = c.netlist();
    assert!(n.shorts.is_empty(), "{:#?}", n.shorts);
    assert!(
        n.unrouted(View::Breadboard).is_empty(),
        "{:#?}",
        n.unrouted(View::Breadboard)
    );
    assert!(c.parts.iter().all(|p| p.bb.is_some()));
    // Ground wires are black, the supply red, signals neither.
    let view = c.breadboard_view();
    for w in &view.wires {
        match w.net.as_deref() {
            Some("GND") => assert_eq!(w.color, "black", "{w:?}"),
            Some("3V3") => assert_eq!(w.color, "red", "{w:?}"),
            _ => assert!(w.color != "black" && w.color != "red", "{w:?}"),
        }
    }
    assert!(c
        .breadboard
        .wires
        .iter()
        .all(|w| w.origin == Origin::tool("auto-breadboard")));
    assert!(
        c.parts.iter().all(|p| p.origin == ai),
        "placement keeps who added the part"
    );
    // Same input, same layout.
    let mut again = c.clone();
    again.breadboard.wires.clear();
    for p in again.parts.iter_mut() {
        p.bb = None;
    }
    again.breadboard.boards.clear();
    again
        .apply_json(json!({"op": "auto_breadboard"}), &ai)
        .unwrap();
    assert_eq!(again.breadboard, c.breadboard);
}

#[test]
fn imported_kicad_netlist_goes_onto_a_breadboard() {
    let me = Origin::manual("you");
    let mut src = Circuit::new("divider");
    for v in [
        json!({"op": "place_part", "part": "arduino-nano", "ref": "U1"}),
        json!({"op": "place_part", "part": "resistor", "ref": "R1", "value": "10k"}),
        json!({"op": "place_part", "part": "resistor", "ref": "R2", "value": "20k"}),
        json!({"op": "place_part", "part": "capacitor-ceramic", "ref": "C1"}),
        json!({"op": "connect", "a": "U1.5V", "b": "R1.1"}),
        json!({"op": "connect", "a": "R1.2", "b": "R2.1"}),
        json!({"op": "connect", "a": "R2.2", "b": "U1.GND"}),
        json!({"op": "connect", "a": "R1.2", "b": "U1.A0"}),
        json!({"op": "connect", "a": "C1.1", "b": "U1.A0"}),
        json!({"op": "connect", "a": "C1.2", "b": "U1.GND"}),
    ] {
        src.apply_json(v, &me).unwrap();
    }
    let net = export::kicad_netlist(&src);
    let imported = import::kicad_netlist(&net).unwrap();
    let mut c = import::to_circuit("divider", &imported, &me).unwrap();
    assert_eq!(
        c.parts.iter().map(|p| p.part.as_str()).collect::<Vec<_>>(),
        ["capacitor-ceramic", "resistor", "resistor", "arduino-nano"]
    );
    c.apply_json(json!({"op": "auto_breadboard"}), &me).unwrap();
    let n = c.netlist();
    assert!(n.shorts.is_empty(), "{:#?}", n.shorts);
    assert!(
        n.unrouted(View::Breadboard).is_empty(),
        "{:#?}",
        n.unrouted(View::Breadboard)
    );
    let names: Vec<_> = n.nets.iter().map(|x| x.name.as_str()).collect();
    assert!(names.contains(&"5V") && names.contains(&"GND"), "{names:?}");
}
