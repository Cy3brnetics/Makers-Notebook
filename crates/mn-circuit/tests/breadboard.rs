//! Breadboard tie-point connectivity (written before the model).

use mn_circuit::breadboard::{BoardKind, Layout};
use mn_circuit::{Circuit, Origin};
use serde_json::json;

fn group(kind: BoardKind, split: bool, hole: &str) -> String {
    Layout::new(kind, split)
        .group_of(hole)
        .unwrap_or_else(|| panic!("{hole} is not a hole"))
}

#[test]
fn terminal_strips_are_columns_of_five_split_by_the_channel() {
    for kind in [BoardKind::Full, BoardKind::Half, BoardKind::Mini] {
        let g = |h| group(kind, true, h);
        assert_eq!(g("a1"), g("e1"));
        assert_ne!(g("e1"), g("f1"), "the centre channel separates e and f");
        assert_eq!(g("f1"), g("j1"));
        assert_ne!(g("a1"), g("a2"));
    }
    assert_eq!(Layout::new(BoardKind::Full, true).holes().len(), 830);
    assert_eq!(Layout::new(BoardKind::Half, true).holes().len(), 400);
    assert_eq!(Layout::new(BoardKind::Mini, true).holes().len(), 170);
    assert!(
        Layout::new(BoardKind::Mini, true).group_of("tp3").is_none(),
        "mini boards have no rails"
    );
    assert!(Layout::new(BoardKind::Half, true).group_of("a31").is_none());
}

#[test]
fn power_rails_split_in_the_middle_of_full_boards() {
    assert_ne!(
        group(BoardKind::Full, true, "tp3"),
        group(BoardKind::Full, true, "tp61"),
        "split rails"
    );
    assert_eq!(
        group(BoardKind::Full, true, "tp3"),
        group(BoardKind::Full, true, "tp31")
    );
    assert_eq!(
        group(BoardKind::Full, false, "tp3"),
        group(BoardKind::Full, false, "tp61"),
        "bridged"
    );
    assert_eq!(
        group(BoardKind::Half, true, "tn2"),
        group(BoardKind::Half, true, "tn30"),
        "half boards are continuous"
    );
    assert_ne!(
        group(BoardKind::Half, true, "tp2"),
        group(BoardKind::Half, true, "tn2")
    );
    assert!(
        Layout::new(BoardKind::Full, true).group_of("tp8").is_none(),
        "gap between groups of five"
    );
}

#[test]
fn dip_straddling_the_channel_has_no_shorts_but_one_side_does() {
    let me = Origin::manual("you");
    let mut c = Circuit::new("dip");
    c.apply_json(json!({"op": "add_breadboard", "kind": "half"}), &me)
        .unwrap();
    // Pin 1 in f10 with the body over the channel: pins 1-4 in row f, 5-8 in row e.
    c.apply_json(
        json!({"op": "place_part", "part": "ne555", "ref": "U1", "at": "bb1:f10", "rot": 90}),
        &me,
    )
    .unwrap();
    let n = c.netlist();
    assert!(n.shorts.is_empty(), "{:#?}", n.shorts);
    let bb = c.breadboard_view();
    let holes: Vec<_> = bb.parts[0]
        .pins
        .iter()
        .map(|p| p.hole.clone().unwrap())
        .collect();
    assert_eq!(
        holes,
        ["bb1:f10", "bb1:f11", "bb1:f12", "bb1:f13", "bb1:e13", "bb1:e12", "bb1:e11", "bb1:e10"]
    );

    // Rotated so both rows are in the same half: pins 1 and 8 share a strip.
    c.apply_json(
        json!({"op": "move", "ref": "U1", "view": "breadboard", "to": "bb1:a10", "rot": 0}),
        &me,
    )
    .unwrap();
    let n = c.netlist();
    assert!(
        n.shorts.iter().any(|s| s.part.as_deref() == Some("U1")),
        "{:#?}",
        n.shorts
    );
}

#[test]
fn wires_join_strips_and_modules_off_the_board_join_by_pin() {
    let me = Origin::manual("you");
    let mut c = Circuit::new("wires");
    c.apply_json(json!({"op": "add_breadboard", "kind": "mini"}), &me)
        .unwrap();
    c.apply_json(json!({"op": "place_part", "part": "resistor", "ref": "R1", "value": "1k", "at": "bb1:a1", "span": 4}), &me).unwrap();
    c.apply_json(
        json!({"op": "place_part", "part": "ssd1306-oled", "ref": "U2"}),
        &me,
    )
    .unwrap();
    c.apply_json(json!({"op": "add_wire", "view": "breadboard", "from": "bb1:b5", "to": "U2.SDA", "color": "blue"}), &me).unwrap();
    let n = c.netlist();
    let pins: Vec<String> = n
        .net_of("R1.2")
        .unwrap()
        .pins
        .iter()
        .map(|p| p.to_string())
        .collect();
    assert_eq!(pins, ["R1.2", "U2.4"]);
    // Hover highlight: every hole in the strip and the module pin share the net.
    let bb = c.breadboard_view();
    let net = bb.parts.iter().find(|p| p.reference == "R1").unwrap().pins[1]
        .net
        .clone()
        .unwrap();
    let lit: Vec<_> = bb.boards[0]
        .holes
        .iter()
        .filter(|h| h.net.as_deref() == Some(net.as_str()))
        .map(|h| h.id.as_str())
        .collect();
    assert_eq!(lit, ["a5", "b5", "c5", "d5", "e5"]);
}

#[test]
fn unknown_holes_and_off_grid_moves_are_rejected_with_help() {
    let me = Origin::manual("you");
    let mut c = Circuit::new("bad");
    c.apply_json(json!({"op": "add_breadboard", "kind": "half"}), &me)
        .unwrap();
    let e = c
        .apply_json(
            json!({"op": "place_part", "part": "resistor", "at": "bb1:k3"}),
            &me,
        )
        .unwrap_err();
    assert!(e.to_string().contains("k3"), "{e}");
    let e = c
        .apply_json(
            json!({"op": "place_part", "part": "resistor", "at": "bb9:a3"}),
            &me,
        )
        .unwrap_err();
    assert!(e.suggestions.contains(&"bb1".to_string()), "{e}");
}
