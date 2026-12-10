//! Built-in router and DRC on small boards (written before the router).

use mn_circuit::router::{autoroute, RouteOptions};
use mn_circuit::{Circuit, Origin, Severity};
use serde_json::json;

fn me() -> Origin {
    Origin::manual("you")
}

fn place(c: &mut Circuit, part: &str, r: &str, x: f64, y: f64, rot: f64) {
    c.apply_json(json!({"op": "place_part", "part": part, "ref": r}), &me())
        .unwrap();
    c.apply_json(json!({"op": "set_board_size", "w": 40, "h": 30}), &me())
        .unwrap();
    c.apply_json(
        json!({"op": "move", "ref": r, "view": "pcb", "to": [x, y], "rot": rot}),
        &me(),
    )
    .unwrap();
}

#[test]
fn routes_a_simple_net_and_drc_is_clean() {
    let mut c = Circuit::new("two");
    place(&mut c, "resistor", "R1", 5.0, 10.0, 0.0);
    place(&mut c, "resistor", "R2", 5.0, 20.0, 0.0);
    c.apply_json(json!({"op": "connect", "a": "R1.2", "b": "R2.1"}), &me())
        .unwrap();
    let before = c.drc();
    assert!(before.iter().any(|i| i.code == "unrouted"), "{before:#?}");
    let rep = autoroute(&mut c, &RouteOptions::default(), &mut |_| true);
    assert!(rep.failed.is_empty(), "{rep:?}");
    assert_eq!(rep.routed, ["Net-(R1-Pad2)"]);
    let drc = c.drc();
    assert!(drc.iter().all(|i| i.severity < Severity::Error), "{drc:#?}");
    // The trace starts and ends exactly on the pad centres.
    let t = &c.pcb.traces[0];
    let ends = [t.pts[0], *t.pts.last().unwrap()];
    for want in [[15.16, 10.0], [5.0, 20.0]] {
        assert!(
            ends.iter()
                .any(|e| (e[0] - want[0]).abs() < 1e-6 && (e[1] - want[1]).abs() < 1e-6),
            "{ends:?} vs {want:?}"
        );
    }
}

#[test]
fn crossing_nets_use_both_layers() {
    // Two nets that must cross: R1.1-R2.2 and R1.2-R2.1 with R2 rotated under R1.
    let mut c = Circuit::new("cross");
    place(&mut c, "resistor", "R1", 5.0, 8.0, 0.0);
    place(&mut c, "resistor", "R2", 5.0, 20.0, 0.0);
    c.apply_json(json!({"op": "connect", "a": "R1.1", "b": "R2.2"}), &me())
        .unwrap();
    c.apply_json(json!({"op": "connect", "a": "R1.2", "b": "R2.1"}), &me())
        .unwrap();
    let rep = autoroute(&mut c, &RouteOptions::default(), &mut |_| true);
    assert!(rep.failed.is_empty(), "{rep:?}");
    let layers: std::collections::BTreeSet<_> = c.pcb.traces.iter().map(|t| t.layer).collect();
    assert!(
        layers.len() == 2 || !c.pcb.vias.is_empty(),
        "crossing needs the second layer"
    );
    assert!(
        c.drc().iter().all(|i| i.severity < Severity::Error),
        "{:#?}",
        c.drc()
    );
}

#[test]
fn impossible_nets_are_reported_and_left_as_ratsnest() {
    // A pad walled in by a ring of GND copper on both layers cannot be reached.
    let mut c = Circuit::new("walled");
    place(&mut c, "resistor", "R1", 5.0, 15.0, 0.0);
    place(&mut c, "header-1x2", "J1", 30.0, 15.0, 0.0);
    c.apply_json(json!({"op": "connect", "a": "R1.1", "b": "J1.1"}), &me())
        .unwrap();
    for layer in ["top", "bottom"] {
        c.apply_json(json!({"op": "add_trace", "layer": layer, "net": "WALL", "width": 0.5, "points": [[2.0, 12.0], [8.0, 12.0], [8.0, 18.0], [2.0, 18.0], [2.0, 12.0]]}), &me()).unwrap();
    }
    let rep = autoroute(&mut c, &RouteOptions::default(), &mut |_| true);
    assert_eq!(rep.failed, ["Net-(J1-Pad1)"], "{rep:?}");
    let drc = c.drc();
    assert!(
        drc.iter()
            .any(|i| i.code == "unrouted" && i.nets == ["Net-(J1-Pad1)"]),
        "{drc:#?}"
    );
    // The hand-drawn wall is kept and still tagged as yours.
    assert_eq!(c.pcb.traces.iter().filter(|t| t.origin == me()).count(), 2);
}

#[test]
fn drc_flags_clearance_overlap_and_edge() {
    let mut c = Circuit::new("drc");
    place(&mut c, "resistor", "R1", 5.0, 10.0, 0.0);
    place(&mut c, "resistor", "R2", 6.0, 10.5, 0.0);
    c.apply_json(json!({"op": "add_trace", "layer": "top", "net": "X", "points": [[0.1, 25.0], [10.0, 25.0]]}), &me()).unwrap();
    let drc = c.drc();
    let codes: std::collections::BTreeSet<_> = drc.iter().map(|i| i.code.as_str()).collect();
    for want in ["courtyard_overlap", "clearance", "edge_clearance"] {
        assert!(codes.contains(want), "{want}: {drc:#?}");
    }
}

#[test]
fn progress_reports_and_cancel() {
    let mut c = Circuit::new("cancel");
    place(&mut c, "resistor", "R1", 5.0, 8.0, 0.0);
    place(&mut c, "resistor", "R2", 5.0, 20.0, 0.0);
    c.apply_json(json!({"op": "connect", "a": "R1.1", "b": "R2.1"}), &me())
        .unwrap();
    c.apply_json(json!({"op": "connect", "a": "R1.2", "b": "R2.2"}), &me())
        .unwrap();
    let mut seen = 0;
    let rep = autoroute(&mut c, &RouteOptions::default(), &mut |p| {
        seen += 1;
        assert!(p.done <= p.total);
        false
    });
    assert!(seen >= 1);
    assert!(rep.cancelled);
}
