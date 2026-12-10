// Doorbell enclosure. Change the size with the customizer variables below.

/* [Size] */
box_width = 60; // [40:1:120] outer width in mm
box_depth = 40; // [30:1:100] outer depth in mm
box_height = 25; // [15:1:60] outer height in mm
wall = 2; // [1:0.5:4] wall thickness in mm

/* [Hidden] */
$fn = 48;

difference() {
  cube([box_width, box_depth, box_height]);
  translate([wall, wall, wall])
    cube([box_width - 2 * wall, box_depth - 2 * wall, box_height]);
  // button hole
  translate([box_width / 2, box_depth / 2, -1])
    cylinder(d = 12, h = wall + 2);
}
