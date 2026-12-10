// mn_box.scad: composable boxes, bins and enclosures (Maker's Notebook, §3.12.6).
//
//   use <mn_box/mn_box.scad>
//   mn_box(w=100, d=60, h=35, layout=["x", 0.5, [], ["y", 0.5, [], []]], view="open");
//
// Units are millimetres. Outer dimensions are given; walls grow inward.
// Works with OpenSCAD 2021.01 and later (CGAL or Manifold).
//
// Compartment layouts are trees: [] is one compartment, and
// ["x", f, A, B] splits the space at fraction f (0..1) of its width into A
// (left) and B (right); "y" splits front/back. Nest freely.

mn_eps = 0.01;

// ------------------------------------------------------------ outlines

// 2D outline. shape: "rounded" | "sharp" | "circle" | "oval" | "hexagon" | "heart" | "custom"
// "custom" uses $mn_outline: a flat polygon or list of nested contours with points in 0..1, scaled to w x d
// (Box studio imports it from an SVG or DXF file).
module box_outline(w, d, radius = 4, shape = "rounded") {
    if (shape == "custom" && !is_undef($mn_outline) && len($mn_outline) > 0) {
        rings = is_list($mn_outline[0][0]) ? $mn_outline : [$mn_outline];
        paths = [for (i = 0, start = 0; i < len(rings); start = start + len(rings[i]), i = i + 1)
            [for (j = [0:len(rings[i])-1]) start + j]];
        scale([w, d]) polygon(points = [for (ring = rings) each ring], paths = paths);
    } else if (shape == "sharp") {
        square([w, d]);
    } else if (shape == "circle") {
        translate([w / 2, d / 2]) circle(d = min(w, d), $fn = 96);
    } else if (shape == "oval") {
        translate([w / 2, d / 2]) scale([w / 2, d / 2]) circle(r = 1, $fn = 96);
    } else if (shape == "hexagon") {
        translate([w / 2, d / 2]) scale([w / 2, d / sqrt(3)]) circle(r = 1, $fn = 6);
    } else if (shape == "heart") {
        s = min(w, d);
        translate([w / 2, d * 0.08]) scale([w / s, d / s]) rotate(45)
            union() {
                square(s * 0.62);
                translate([s * 0.31, s * 0.62]) circle(d = s * 0.62, $fn = 64);
                translate([s * 0.62, s * 0.31]) circle(d = s * 0.62, $fn = 64);
            }
    } else {
        r = max(mn_eps, min(radius, w / 2 - mn_eps, d / 2 - mn_eps));
        translate([r, r]) offset(r = r, $fn = 48) square([w - 2 * r, d - 2 * r]);
    }
}

// The outline shrunk by `by` (positive = inward).
module box_inset(w, d, radius, shape, by) {
    offset(delta = -by) box_outline(w, d, radius, shape);
}

// ------------------------------------------------------------ shells

// Hollow base. draft: degrees of inward taper on the outside (eases release).
module box_shell(w, d, h, wall = 2, floor = 1.6, radius = 4, shape = "rounded", draft = 0) {
    taper = draft > 0 ? 1 - 2 * tan(draft) * h / min(w, d) : 1;
    difference() {
        translate([w / 2, d / 2, 0]) linear_extrude(h, scale = taper) translate([-w / 2, -d / 2]) box_outline(w, d, radius, shape);
        translate([0, 0, floor]) linear_extrude(h) box_inset(w, d, radius, shape, wall);
    }
}

// Lid: a cap of height h with an inner lip that drops into the base.
module box_lid(w, d, h = 8, wall = 2, top = 1.6, radius = 4, shape = "rounded", lip = 3, clearance = 0.25) {
    difference() {
        linear_extrude(h) box_outline(w, d, radius, shape);
        translate([0, 0, top]) linear_extrude(h) box_inset(w, d, radius, shape, wall);
    }
    // Lip ring hanging below the rim.
    translate([0, 0, -lip]) linear_extrude(lip + mn_eps) difference() {
        box_inset(w, d, radius, shape, wall + clearance);
        box_inset(w, d, radius, shape, 2 * wall + clearance);
    }
}

// ----------------------------------------------------------- dividers

// Walls for a compartment tree inside the rectangle [x0,x0+cw] x [y0,y0+cd].
module box_layout(node, x0, y0, cw, cd, h, t = 1.2) {
    if (len(node) == 4) {
        f = node[1];
        if (node[0] == "x") {
            xs = x0 + cw * f;
            translate([xs - t / 2, y0, 0]) cube([t, cd, h]);
            box_layout(node[2], x0, y0, xs - x0 - t / 2, cd, h, t);
            box_layout(node[3], xs + t / 2, y0, x0 + cw - xs - t / 2, cd, h, t);
        } else {
            ys = y0 + cd * f;
            translate([x0, ys - t / 2, 0]) cube([cw, t, h]);
            box_layout(node[2], x0, y0, cw, ys - y0 - t / 2, h, t);
            box_layout(node[3], x0, ys + t / 2, cw, y0 + cd - ys - t / 2, h, t);
        }
    }
}

// Finger scoops: a concave fillet against the front wall of every compartment.
module box_scoops(node, x0, y0, cw, cd, r, t = 1.2) {
    if (len(node) == 4) {
        f = node[1];
        if (node[0] == "x") {
            xs = x0 + cw * f;
            box_scoops(node[2], x0, y0, xs - x0 - t / 2, cd, r, t);
            box_scoops(node[3], xs + t / 2, y0, x0 + cw - xs - t / 2, cd, r, t);
        } else {
            ys = y0 + cd * f;
            box_scoops(node[2], x0, y0, cw, ys - y0 - t / 2, r, t);
            box_scoops(node[3], x0, ys + t / 2, cw, y0 + cd - ys - t / 2, r, t);
        }
    } else if (r > 0 && cd > r && cw > 0) {
        translate([x0, y0, 0]) difference() {
            cube([cw, r, r]);
            translate([-mn_eps, r, r]) rotate([0, 90, 0]) cylinder(r = r, h = cw + 2 * mn_eps, $fn = 48);
        }
    }
}

// Dividers and scoops for a box of outer size w x d, as one solid to union with the shell.
// Dividers are clipped to the inside of the outline, so they end at the wall
// for round, heart and custom shapes too.
module box_dividers(w, d, h, wall = 2, floor = 1.6, layout = [], thickness = 1.2, scoop = 0, below_rim = 0.5, radius = 4, shape = "sharp") {
    intersection() {
        translate([wall, wall, floor - mn_eps]) {
            box_layout(layout, 0, 0, w - 2 * wall, d - 2 * wall, h - floor - below_rim, thickness);
            box_scoops(layout, 0, 0, w - 2 * wall, d - 2 * wall, scoop, thickness);
        }
        translate([0, 0, floor - 1]) linear_extrude(h + 2) box_inset(w, d, radius, shape, wall - 0.05);
    }
}

// --------------------------------------------------------------- hinges

// Print-in-place hinge along X, centred on the origin: alternating knuckles
// with conical pins, printable without supports. Leaf a = even knuckles.
module box_hinge_pip(length = 40, knuckles = 5, d = 6, clearance = 0.3, leaf = "both") {
    k = length / knuckles;
    for (i = [0 : knuckles - 1]) {
        if (leaf == "both" || (leaf == "a" && i % 2 == 0) || (leaf == "b" && i % 2 == 1)) {
            translate([-length / 2 + i * k + (i == 0 ? 0 : clearance / 2), 0, 0]) rotate([0, 90, 0]) difference() {
                cylinder(d = d, h = k - (i == 0 || i == knuckles - 1 ? clearance / 2 : clearance), $fn = 40);
                if (i % 2 == 1) {
                    // Sockets receive the cones of the neighbours.
                    translate([0, 0, -mn_eps]) cylinder(d1 = d * 0.55 + clearance, d2 = 0, h = d * 0.35, $fn = 32);
                    translate([0, 0, k - clearance + mn_eps]) mirror([0, 0, 1]) cylinder(d1 = d * 0.55 + clearance, d2 = 0, h = d * 0.35, $fn = 32);
                }
            }
            if (i % 2 == 0) {
                // Cones pointing into the odd neighbours.
                if (i > 0) translate([-length / 2 + i * k + clearance / 2, 0, 0]) rotate([0, -90, 0]) cylinder(d1 = d * 0.55, d2 = 0, h = d * 0.35 - clearance, $fn = 32);
                if (i < knuckles - 1) translate([-length / 2 + (i + 1) * k - clearance / 2, 0, 0]) rotate([0, 90, 0]) cylinder(d1 = d * 0.55, d2 = 0, h = d * 0.35 - clearance, $fn = 32);
            }
        }
    }
}

// Hinge knuckles with a through hole for a 1.75 mm filament pin or an M3 screw.
module box_hinge_pinned(length = 40, knuckles = 5, d = 7, pin_diameter = 1.9, clearance = 0.3) {
    k = length / knuckles;
    for (i = [0 : knuckles - 1])
        translate([-length / 2 + i * k + clearance / 2, 0, 0]) rotate([0, 90, 0]) difference() {
            cylinder(d = d, h = k - clearance, $fn = 40);
            translate([0, 0, -mn_eps]) cylinder(d = pin_diameter, h = k + 1, $fn = 24);
        }
}

// --------------------------------------------------------------- closures

// Snap latch: a flexible tongue with a bump (on the lid) and a matching catch recess (cut from the base).
module box_clasp_snap(width = 12, height = 10, thickness = 1.6, engagement_depth = 1, part = "tongue") {
    if (part == "tongue") {
        cube([width, thickness, height]);
        translate([0, 0, height * 0.25]) rotate([0, 90, 0]) linear_extrude(width) polygon([[0, 0], [-height * 0.2, -engagement_depth], [-height * 0.4, 0]]);
    } else {
        translate([-0.3, -engagement_depth - 0.2, 0]) cube([width + 0.6, engagement_depth + 0.2 + mn_eps, height * 0.45]);
    }
}

// Magnet pockets (cutters). Subtract from a rim; positions are [x, y] on the rim plane.
module box_lid_magnetic(positions, magnet_d = 6, magnet_h = 2, tolerance = 0.15) {
    for (p = positions) translate([p[0], p[1], -mn_eps]) cylinder(d = magnet_d + 2 * tolerance, h = magnet_h + tolerance + mn_eps, $fn = 40);
}

// Sliding lid plate with 45° dovetail edges, and the matching track cutter.
module box_lid_slide(w, d, t = 2, clearance = 0.3, part = "lid") {
    e = part == "lid" ? 0 : clearance;
    rotate([90, 0, 0]) linear_extrude(d + e) polygon([[-e, 0], [w + e, 0], [w - t + e, t + e], [t - e, t + e]]);
}

// ------------------------------------------------------- integrations

// Gridfinity base: one foot per 42 mm unit with the standard stepped
// profile (0.8 mm 45°, 1.8 mm vertical, 2.15 mm 45°), optional 6x2 magnets.
module box_gridfinity(units_x = 2, units_y = 1, magnets = false) {
    for (i = [0 : units_x - 1], j = [0 : units_y - 1]) translate([i * 42 + 21, j * 42 + 21, 0]) difference() {
        hull() {
            translate([0, 0, 0]) linear_extrude(mn_eps) offset(r = 0.8, $fn = 24) square(35.6 - 1.6, center = true);
            translate([0, 0, 0.8]) linear_extrude(1.8) offset(r = 1.6, $fn = 24) square(35.6 - 1.6, center = true);
            translate([0, 0, 4.75 - mn_eps]) linear_extrude(mn_eps) offset(r = 3.75, $fn = 24) square(41.5 - 7.5, center = true);
        }
        if (magnets)
            for (sx = [-1, 1], sy = [-1, 1]) translate([sx * 13, sy * 13, -mn_eps]) cylinder(d = 6.5, h = 2.4, $fn = 32);
    }
}

// Channel for an O-ring or printed TPU seal along the rim (a cutter, at z = 0 of the rim).
module box_gasket_channel(w, d, radius = 4, shape = "rounded", wall = 2, width = 1.5, depth = 1.2) {
    translate([0, 0, -depth]) linear_extrude(depth + mn_eps) difference() {
        box_inset(w, d, radius, shape, (wall - width) / 2);
        box_inset(w, d, radius, shape, (wall + width) / 2);
    }
}

// Bosses for heat-set inserts (default M3: 4.0 mm hole) or PCB standoffs.
module box_hardware_mounts(points, boss_d = 7, hole_d = 4.0, h = 5) {
    for (p = points) translate([p[0], p[1], 0]) difference() {
        cylinder(d = boss_d, h = h, $fn = 32);
        translate([0, 0, 1]) cylinder(d = hole_d, h = h, $fn = 24);
    }
}

// Slide-in label slot (a cutter): pocket plus a narrower window.
module box_label_slot(w = 40, h = 12, thickness = 0.8, frame = 1.5) {
    translate([-w / 2, -mn_eps, 0]) cube([w, thickness, h]);
    translate([-w / 2 + frame, -1, frame]) cube([w - 2 * frame, 1 + mn_eps, h]);
}

// One leaf of the back hinge of mn_box: knuckles on the seam (z = seam)
// just behind the back wall, joined to the wall by tabs on its own side of
// the seam. The base uses leaf "a" (tabs below), the lid leaf "b" in its own
// frame (tabs below its rim, which ends up above the seam once flipped).
module mn_hinge_leaf(w, d, seam, leaf, clearance = 0.3, hd = 6, knuckles = 5) {
    len_ = w * 0.6;
    k = len_ / knuckles;
    r = hd / 2;
    yc = d + r + 0.4;
    translate([w / 2, yc, seam]) box_hinge_pip(len_, knuckles, hd, clearance, leaf);
    for (i = [0 : knuckles - 1])
        if ((leaf == "a" && i % 2 == 0) || (leaf == "b" && i % 2 == 1))
            translate([w / 2 - len_ / 2 + i * k + clearance / 2 + 0.2, d - 1, seam - r]) cube([k - clearance - 0.4, yc - d + 1, r - clearance]);
}

// ------------------------------------------------------------ assembly

// A complete box. view: "open" (base only, from above), "closed" (lid on),
// "print" (base and flipped lid side by side, flat on the bed).
// lid: "cap" | "hinged" | "none". hinge: "pip" | "pinned".
module mn_box(w = 100, d = 60, h = 35, wall = 2, floor = 1.6, radius = 4, shape = "rounded",
              lid = "cap", lid_h = 8, hinge = "pip", layout = [], divider_t = 1.2, scoop = 0,
              dividers_in_lid = false, magnets = false, gridfinity = false, label = false,
              clearance = 0.25, view = "open") {
    module base() {
        difference() {
            union() {
                box_shell(w, d, h, wall, floor, radius, shape);
                box_dividers(w, d, h, wall, floor, layout, divider_t, scoop, radius = radius, shape = shape);
                if (gridfinity) translate([(w - floor(w / 42) * 42) / 2, (d - floor(d / 42) * 42) / 2, -4.75]) box_gridfinity(max(1, floor(w / 42)), max(1, floor(d / 42)), magnets);
            }
            if (magnets && lid == "cap") translate([0, 0, h - 2]) box_lid_magnetic([[wall / 2 + 4, wall / 2 + 4], [w - wall / 2 - 4, d - wall / 2 - 4]], 6, 2);
            if (label) translate([w / 2, 0, h * 0.3]) box_label_slot(min(50, w * 0.6), min(14, h * 0.4));
        }
        if (lid == "hinged") mn_hinge_leaf(w, d, h, "a", clearance);
    }
    module top() {
        box_lid(w, d, lid_h, wall, floor, radius, shape, 3, clearance);
        if (dividers_in_lid) translate([0, 0, floor]) box_layout(layout, wall, wall, w - 2 * wall, d - 2 * wall, lid_h - floor - 0.5, divider_t);
        if (lid == "hinged") mn_hinge_leaf(w, d, lid_h, "b", clearance);
    }
    if (view == "closed") {
        base();
        if (lid != "none") translate([0, 0, h + lid_h]) mirror([0, 0, 1]) top();
    } else if (view == "print") {
        base();
        if (lid != "none") translate([w + 10, 0, lid_h]) mirror([0, 0, 1]) translate([0, 0, 0]) top();
    } else {
        base();
    }
}
