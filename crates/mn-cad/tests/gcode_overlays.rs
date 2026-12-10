use mn_cad::gcode::parse;

#[test]
fn inch_speed_and_filament_area_apply_to_the_whole_arc() {
    let tp = parse("G20\nM83\nG3 X2 I1 E1 F60\n; filament_diameter = 2");
    let layer = &tp.layers[0];
    assert!(layer.speed.len() > 1);
    assert_eq!(layer.extrude.len(), 6 * layer.speed.len());
    assert_eq!(layer.speed.len(), layer.flow.len());
    for (&speed, &flow) in layer.speed.iter().zip(&layer.flow) {
        assert!((speed - 25.4).abs() < 1e-4);
        assert!((flow - 25.4).abs() < 1e-4);
    }
}

#[test]
fn unknown_samples_and_retraction_origins() {
    let tp = parse("M83\nG1 E-1\nG1 X5 E1\nG92 E0\nG1 X6 E-1\nG1 X7 E1 F600\nG10 L2 X5\nG10\nG11");
    let l = &tp.layers[0];
    assert_eq!(l.retractions, [0., 0., 0., 5., 0., 0., 7., 0., 0.]);
    assert!(l.speed[0].is_nan());
    assert_eq!(l.speed[1], 10.);
    assert!(l.flow.iter().all(|v| v.is_nan()));
}
