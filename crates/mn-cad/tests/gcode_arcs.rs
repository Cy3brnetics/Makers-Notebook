use mn_cad::gcode::{check_bounds, parse, Bed};
use std::f64::consts::{PI, TAU};

#[test]
fn modal_inch_helix_with_absolute_then_incremental_center() {
    let t = parse("G20 G91 M83\nF60\nG0 X1\nG90.1 G3 I0 J0 Z1 E1\nG91.1\nI-1 E1\nG80\nX20 E5");
    let length = 25.4 * (TAU.hypot(1.0) + TAU);
    assert!(t.warnings.is_empty());
    assert_eq!(t.moves, 3);
    assert_eq!(t.min, [-25.4, -25.4, 0.0]);
    assert_eq!(t.max, [25.4; 3]);
    assert!((t.layers[0].extrude_mm - length).abs() < 1e-8);
    assert!((t.estimated_s - (1.0 + length / 25.4)).abs() < 1e-8);
    assert_eq!(t.filament_mm, 50.8);
    for pair in t.layers[0].extrude.chunks_exact(6).collect::<Vec<_>>().windows(2) {
        assert_eq!(&pair[0][3..], &pair[1][..3]);
    }
}

#[test]
fn vertical_planes_capture_below_bed_extrema() {
    for code in ["G18 G2 X2 I1 E1", "G19 G3 Y2 J1 E1"] {
        let t = parse(code);
        assert!(t.warnings.is_empty());
        assert_eq!(t.min[2], -1.0);
        assert_eq!(check_bounds(&t, &Bed::default()).len(), 1);
    }
}

#[test]
fn signed_r_selects_minor_or_major_in_either_direction() {
    for command in ["G2", "G3"] {
        for (radius, length) in [(1, PI / 2.0), (-1, 1.5 * PI)] {
            let t = parse(&format!("{command}X1Y1R{radius}E1"));
            assert!(t.warnings.is_empty());
            assert!((t.layers[0].extrude_mm - length).abs() < 1e-9);
        }
    }
}

#[test]
fn invalid_and_multiturn_vertical_arcs_emit_chords_and_one_warning() {
    let t = parse("G18 G3 Z2 R0.5 E1\nZ4 R1 P2 E2");
    assert_eq!(t.moves, 2);
    assert_eq!(t.warnings.len(), 1);
    assert_eq!(t.max[2], 4.0);
    assert!(t.layers.iter().all(|l| l.extrude.len() == 6 && l.extrude_mm == 2.0));
}
