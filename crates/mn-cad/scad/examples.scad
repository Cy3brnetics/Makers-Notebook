// Renders every mn_box feature once (used by the library's render test).
use <mn_box.scad>
mn_box(w = 90, d = 60, h = 30, layout = ["x", 0.4, [], ["y", 0.5, [], []]], scoop = 8, magnets = true, label = true, view = "print");
translate([0, 80, 0]) mn_box(w = 84, d = 42, h = 20, shape = "hexagon", lid = "hinged", view = "closed");
translate([0, 140, 0]) box_gridfinity(2, 1, true);
translate([100, 140, 0]) box_hardware_mounts([[0, 0], [20, 0]]);
translate([140, 140, 0]) box_hinge_pinned(30, 3);
translate([0, 200, 0]) box_shell(60, 40, 20, shape = "heart", draft = 1);
translate([80, 200, 0]) difference() { cube([40, 6, 10]); translate([20, 0, 2]) box_label_slot(30, 6); }
translate([140, 200, 0]) box_clasp_snap();
translate([170, 200, 0]) box_lid_slide(30, 40);
translate([0, 260, 2]) difference() { box_lid(50, 30); box_gasket_channel(50, 30); }
