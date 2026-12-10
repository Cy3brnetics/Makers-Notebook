//! Typed ops: validation with suggestions, the compact schema, batch apply,
//! the summary, and the file format (written before the ops module).

use mn_circuit::{apply_all, ops_schema, Circuit, Origin, SCHEMA_VERSION};
use serde_json::json;

fn me() -> Origin {
    Origin::manual("you")
}

#[test]
fn mistakes_come_back_with_the_nearest_names() {
    let mut c = Circuit::new("t");
    let e = c
        .apply_json(json!({"op": "place_part", "part": "esp32-devkit-c"}), &me())
        .unwrap_err();
    assert!(e.suggestions.iter().any(|s| s == "esp32-devkitc"), "{e}");
    c.apply_json(
        json!({"op": "place_part", "part": "esp32-devkitc", "ref": "U1"}),
        &me(),
    )
    .unwrap();
    let e = c
        .apply_json(
            json!({"op": "connect", "a": "U1.GPIO 2", "b": "U1.GND"}),
            &me(),
        )
        .unwrap_err();
    assert!(e.suggestions.iter().any(|s| s == "U1.GPIO2"), "{e}");
    let e = c
        .apply_json(
            json!({"op": "connect", "a": "U9.GPIO2", "b": "U1.GND"}),
            &me(),
        )
        .unwrap_err();
    assert!(e.suggestions.iter().any(|s| s == "U1"), "{e}");
    let e = c
        .apply_json(json!({"op": "plaec_part", "part": "resistor"}), &me())
        .unwrap_err();
    assert!(e.suggestions.iter().any(|s| s == "place_part"), "{e}");
    let e = c
        .apply_json(
            json!({"op": "place_part", "part": "resistor", "colour": "red"}),
            &me(),
        )
        .unwrap_err();
    assert!(e.to_string().contains("colour"), "{e}");
    // Silk labels and GPIO names both work.
    c.apply_json(json!({"op": "connect", "a": "U1.VP", "b": "U1.IO4"}), &me())
        .unwrap();
}

#[test]
fn references_are_allocated_and_values_parsed() {
    let mut c = Circuit::new("t");
    let r = c
        .apply_json(
            json!({"op": "place_part", "part": "resistor", "value": "4k7"}),
            &me(),
        )
        .unwrap();
    assert_eq!(r.created, ["R1"]);
    let r = c
        .apply_json(json!({"op": "place_part", "part": "resistor"}), &me())
        .unwrap();
    assert_eq!(r.created, ["R2"]);
    assert_eq!(c.part("R1").unwrap().value, "4.7kΩ");
    assert!(
        c.apply_json(
            json!({"op": "place_part", "part": "resistor", "ref": "R1"}),
            &me()
        )
        .is_err(),
        "duplicate reference"
    );
    c.apply_json(
        json!({"op": "set_value", "ref": "R2", "value": "100k"}),
        &me(),
    )
    .unwrap();
    assert_eq!(c.part("R2").unwrap().value, "100kΩ");
    assert_eq!(c.part("R2").unwrap().edited, Some(me()));
    let e = c
        .apply_json(
            json!({"op": "set_value", "ref": "R2", "value": "lots"}),
            &me(),
        )
        .unwrap_err();
    assert!(e.to_string().contains("lots"));
}

#[test]
fn batches_report_each_failure_and_keep_going() {
    let mut c = Circuit::new("t");
    let ai = Origin::ai("blade", "qwen3.5-9b");
    let rep = apply_all(
        &mut c,
        vec![
            json!({"op": "place_part", "part": "led-5mm"}),
            json!({"op": "place_part", "part": "no-such-part"}),
            json!({"op": "place_part", "part": "resistor", "value": "220"}),
            json!({"op": "connect", "a": "D1.A", "b": "R1.1"}),
        ],
        &ai,
    );
    assert_eq!(rep.applied, 3);
    assert_eq!(rep.errors.len(), 1);
    assert_eq!(rep.errors[0].index, 1);
    assert_eq!(c.links.len(), 1);
    assert_eq!(c.links[0].origin, ai);
}

#[test]
fn schema_is_compact_and_lists_every_op() {
    let s = ops_schema();
    let text = s.to_string();
    assert!(
        text.len() < 6000,
        "compact enough for a small model: {} bytes",
        text.len()
    );
    for name in [
        "place_part",
        "move",
        "rotate",
        "delete",
        "connect",
        "disconnect",
        "add_wire",
        "set_value",
        "set_label",
        "set_board_size",
        "autoplace",
        "autoroute",
        "auto_breadboard",
        "convert_to_pcb",
        "run_erc",
        "run_drc",
    ] {
        assert!(text.contains(name), "{name}");
    }
    assert!(!text.contains("origin"), "models never set origin");
}

#[test]
fn file_format_is_versioned_sorted_and_diffable() {
    let mut c = Circuit::new("fmt");
    for p in ["resistor", "resistor", "led-5mm", "capacitor-ceramic"] {
        c.apply_json(json!({"op": "place_part", "part": p}), &me())
            .unwrap();
    }
    for i in 3..=10 {
        c.apply_json(
            json!({"op": "place_part", "part": "resistor", "ref": format!("R{i}")}),
            &me(),
        )
        .unwrap();
    }
    let text = c.to_json();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["schema_version"], SCHEMA_VERSION);
    let refs: Vec<_> = v["parts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["ref"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        refs,
        ["C1", "D1", "R1", "R2", "R3", "R4", "R5", "R6", "R7", "R8", "R9", "R10"],
        "natural order"
    );
    assert!(text.contains("\n  \"parts\": ["), "pretty printed");
    let back = Circuit::from_json(&text).unwrap();
    assert_eq!(back.to_json(), text);
    let newer = text.replace(
        &format!("\"schema_version\": {SCHEMA_VERSION}"),
        "\"schema_version\": 999",
    );
    assert!(Circuit::from_json(&newer).unwrap_err().contains("newer"));
}

#[test]
fn summary_names_parts_nets_and_problems() {
    let mut c = Circuit::new("sum");
    c.apply_json(
        json!({"op": "place_part", "part": "esp32-devkitc", "ref": "U1"}),
        &me(),
    )
    .unwrap();
    c.apply_json(
        json!({"op": "place_part", "part": "led-5mm", "ref": "D1"}),
        &me(),
    )
    .unwrap();
    c.apply_json(
        json!({"op": "connect", "a": "U1.GPIO2", "b": "D1.A"}),
        &me(),
    )
    .unwrap();
    c.apply_json(json!({"op": "connect", "a": "U1.GND", "b": "D1.K"}), &me())
        .unwrap();
    let s = c.summary();
    assert!(s.contains("U1") && s.contains("ESP32-DevKitC"), "{s}");
    assert!(s.contains("GND"), "{s}");
    assert!(
        s.contains("led_no_resistor") || s.contains("series resistor"),
        "{s}"
    );
    assert!(s.len() < 4000, "{}", s.len());
}
