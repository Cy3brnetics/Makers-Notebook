//! The command layer: file-based ops, the bundle, exports, the catalog.

use mn_circuit::{api, store, Origin};
use serde_json::json;

#[test]
fn file_ops_bundle_and_exports() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    store::create(root, "circuits/blink.circuit.json", "blink").unwrap();
    let ai = Origin::ai("blade", "qwen3.5-9b");
    let ops = vec![
        json!({"op": "place_part", "part": "esp32-devkitc"}),
        json!({"op": "place_part", "part": "resistor", "value": "220"}),
        json!({"op": "place_part", "part": "led-5mm"}),
        json!({"op": "connect", "a": "U1.GPIO2", "b": "R1.1"}),
        json!({"op": "connect", "a": "R1.2", "b": "D1.A"}),
        json!({"op": "connect", "a": "D1.K", "b": "U1.GND"}),
        json!({"op": "nope"}),
    ];
    let (b, rep) = api::apply_file(root, "circuits/blink.circuit.json", ops, &ai).unwrap();
    assert_eq!(rep.applied, 6);
    assert_eq!(rep.errors.len(), 1);
    assert_eq!(b.circuit.parts.len(), 3);
    assert_eq!(b.nets.len(), 3);
    assert!(b.origins.text.contains("qwen3.5-9b"));
    let (b, _) = api::apply_file(
        root,
        "circuits/blink.circuit.json",
        vec![
            json!({"op": "auto_breadboard"}),
            json!({"op": "convert_to_pcb"}),
        ],
        &Origin::manual("you"),
    )
    .unwrap();
    assert!(!b.breadboard.wires.is_empty() && !b.pcb.footprints.is_empty());
    let (b, r) =
        api::autoroute_file(root, "circuits/blink.circuit.json", Some(3), &mut |_| true).unwrap();
    assert!(r.failed.is_empty(), "{r:?}");
    assert!(b.drc.iter().all(|i| i.code != "unrouted"));
    let files = api::export_file(root, "circuits/blink.circuit.json", "all", None).unwrap();
    for want in [
        "circuits/blink-export/blink.kicad_pcb",
        "circuits/blink-export/gerbers/blink.drl",
        "circuits/blink-export/blink-pcb.png",
        "circuits/blink-export/blink-bom.md",
    ] {
        assert!(files.iter().any(|f| f == want), "{want} in {files:?}");
        assert!(root.join(want).exists());
    }
    assert!(
        api::export_file(root, "../x.circuit.json", "all", None).is_err(),
        "stays inside the project"
    );
    let cat = api::catalog();
    assert!(cat.iter().any(|e| e.id == "uda1334a" && !e.body.is_empty()));
    assert!(
        !cat.iter().any(|e| e.id == "header-1x37"),
        "hidden sizes stay out of the palette"
    );
}
