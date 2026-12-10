//! Breadboard → PCB placement reports parts that did not fit, and DRC flags
//! copper islands that reach no pad (written before the fixes).

use mn_circuit::{Circuit, Origin};
use serde_json::json;

fn me() -> Origin {
    Origin::manual("you")
}

fn parts(c: &mut Circuit, n: usize) {
    for i in 1..=n {
        c.apply_json(
            json!({"op": "place_part", "part": "resistor", "ref": format!("R{i}")}),
            &me(),
        )
        .unwrap();
    }
}

#[test]
fn too_small_board_reports_parts_left_off_it() {
    let mut c = Circuit::new("tiny");
    parts(&mut c, 6);
    let r = c
        .apply_json(json!({"op": "convert_to_pcb", "w": 12, "h": 6}), &me())
        .unwrap();
    let rep = r.report.expect("convert reports what did not fit");
    let off: Vec<String> = serde_json::from_value(rep["off_board"].clone()).unwrap();
    assert!(!off.is_empty(), "{rep}");
    assert!(off.iter().all(|r| r.starts_with('R')), "{off:?}");
    assert!(r.message.contains("did not fit"), "{}", r.message);
    // The same parts are what DRC calls off the board.
    let drc = c.drc();
    for r in &off {
        assert!(
            drc.iter()
                .any(|i| i.code == "off_board" && i.at.contains(r)),
            "{r}: {drc:#?}"
        );
    }
    // Direct call: the count is returned too.
    let got = mn_circuit::pcb::convert(&mut c, Some((12.0, 6.0)), &me()).unwrap();
    assert!(!got.off_board.is_empty());
    assert_eq!(got.placed.len(), 6);
}

#[test]
fn roomy_board_reports_nothing_off_it() {
    let mut c = Circuit::new("roomy");
    parts(&mut c, 3);
    let r = c
        .apply_json(json!({"op": "convert_to_pcb", "w": 80, "h": 60}), &me())
        .unwrap();
    assert!(r.report.is_none(), "{:?}", r.report);
    assert!(!r.message.contains("did not fit"));
    let got = mn_circuit::pcb::convert(&mut c, None, &me()).unwrap();
    assert!(got.off_board.is_empty());
}

#[test]
fn drc_flags_copper_that_reaches_no_pad() {
    let mut c = Circuit::new("island");
    parts(&mut c, 2);
    c.apply_json(json!({"op": "set_board_size", "w": 40, "h": 30}), &me())
        .unwrap();
    c.apply_json(
        json!({"op": "move", "ref": "R1", "view": "pcb", "to": [5.0, 5.0], "rot": 0.0}),
        &me(),
    )
    .unwrap();
    c.apply_json(
        json!({"op": "move", "ref": "R2", "view": "pcb", "to": [5.0, 12.0], "rot": 0.0}),
        &me(),
    )
    .unwrap();
    // A stub far from every pad.
    c.apply_json(json!({"op": "add_trace", "layer": "top", "net": "STRAY", "points": [[20.0, 22.0], [30.0, 22.0]]}), &me()).unwrap();
    let drc = c.drc();
    let hits: Vec<_> = drc.iter().filter(|i| i.code == "isolated_copper").collect();
    assert_eq!(hits.len(), 1, "{drc:#?}");
    assert_eq!(hits[0].nets, ["STRAY"]);
    assert!(hits[0].severity == mn_circuit::Severity::Warning);
}

#[test]
fn routed_copper_is_not_isolated() {
    let mut c = Circuit::new("ok");
    parts(&mut c, 2);
    c.apply_json(json!({"op": "set_board_size", "w": 40, "h": 30}), &me())
        .unwrap();
    c.apply_json(
        json!({"op": "move", "ref": "R1", "view": "pcb", "to": [5.0, 10.0], "rot": 0.0}),
        &me(),
    )
    .unwrap();
    c.apply_json(
        json!({"op": "move", "ref": "R2", "view": "pcb", "to": [5.0, 20.0], "rot": 0.0}),
        &me(),
    )
    .unwrap();
    c.apply_json(json!({"op": "connect", "a": "R1.2", "b": "R2.1"}), &me())
        .unwrap();
    let rep = mn_circuit::router::autoroute(&mut c, &Default::default(), &mut |_| true);
    assert!(rep.failed.is_empty());
    let drc = c.drc();
    assert!(drc.iter().all(|i| i.code != "isolated_copper"), "{drc:#?}");
}
