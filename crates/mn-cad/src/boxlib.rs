//! The bundled `mn_box.scad` library (§3.12.6) and the Box Studio file
//! format: a generated `.scad` whose parameters live in a marked block, so
//! the studio and hand edits round-trip (§3.12.5).

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MN_BOX_SCAD: &str = include_str!("../scad/mn_box.scad");
pub const EXAMPLES_SCAD: &str = include_str!("../scad/examples.scad");
/// Folder name under a library dir: `use <mn_box/mn_box.scad>`.
pub const LIB_DIR: &str = "mn_box";

pub const BEGIN: &str = "// --- mn_box studio parameters (edit here or in Box studio) ---";
pub const END: &str = "// --- end of studio parameters ---";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BoxParams {
    pub w: f64,
    pub d: f64,
    pub h: f64,
    pub wall: f64,
    pub floor: f64,
    pub radius: f64,
    pub shape: String,
    pub lid: String,
    pub lid_h: f64,
    /// Compartment tree: `[]` or `["x"|"y", fraction, A, B]`.
    pub layout: Value,
    pub divider_t: f64,
    pub scoop: f64,
    pub dividers_in_lid: bool,
    pub magnets: bool,
    pub gridfinity: bool,
    pub label: bool,
    pub clearance: f64,
    pub view: String,
    /// `shape = "custom"`: polygon points `[[x, y], …]` in 0..1 of width and
    /// depth (written as `$mn_outline`, so older studio files keep working).
    pub outline: Value,
}

impl Default for BoxParams {
    fn default() -> Self {
        BoxParams {
            w: 100.0,
            d: 60.0,
            h: 35.0,
            wall: 2.0,
            floor: 1.6,
            radius: 4.0,
            shape: "rounded".into(),
            lid: "cap".into(),
            lid_h: 8.0,
            layout: Value::Array(vec![]),
            divider_t: 1.2,
            scoop: 0.0,
            dividers_in_lid: false,
            magnets: false,
            gridfinity: false,
            label: false,
            clearance: 0.25,
            view: "open".into(),
            outline: Value::Array(vec![]),
        }
    }
}

const SHAPES: &[&str] = &["rounded", "sharp", "circle", "oval", "hexagon", "heart", "custom"];
const LIDS: &[&str] = &["cap", "hinged", "none"];
const VIEWS: &[&str] = &["open", "closed", "print"];

fn check_layout(v: &Value, depth: usize) -> Result<(), String> {
    match v {
        Value::Array(a) if a.is_empty() => Ok(()),
        Value::Array(a) if a.len() == 4 && depth < 12 => {
            if !matches!(a[0].as_str(), Some("x") | Some("y")) {
                return Err("layout split axis must be \"x\" or \"y\"".into());
            }
            let f = a[1].as_f64().ok_or("layout split fraction must be a number")?;
            if !(0.05..=0.95).contains(&f) {
                return Err("layout split fraction must be between 0.05 and 0.95".into());
            }
            check_layout(&a[2], depth + 1)?;
            check_layout(&a[3], depth + 1)
        }
        _ => Err("layout must be [] or [axis, fraction, A, B] (at most 12 levels)".into()),
    }
}

fn check_outline(v: &Value, required: bool) -> Result<(), String> {
    let pts = v
        .as_array()
        .ok_or("outline must be a list of [x, y] points")?;
    if pts.is_empty() && !required {
        return Ok(());
    }
    let nested = pts
        .first()
        .and_then(|p| p.get(0))
        .is_some_and(Value::is_array);
    let contours = if nested {
        pts.iter().collect()
    } else {
        vec![v]
    };
    type Point = [i64; 2];
    fn cross(a: Point, b: Point, c: Point) -> i64 {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    }
    fn inside(p: Point, ring: &[Point]) -> bool {
        let mut hit = false;
        for (&a, &b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
            if (a[1] > p[1]) != (b[1] > p[1]) && (cross(a, b, p) > 0) == (b[1] > a[1]) {
                hit = !hit;
            }
        }
        hit
    }
    let mut rings: Vec<Vec<Point>> = Vec::new();
    let mut edges = Vec::<(Point, Point, usize, usize)>::new();
    for contour in contours {
        let pts = contour.as_array().ok_or("expected a contour")?;
        if pts.len() < 3 || edges.len() + pts.len() > 4000 {
            return Err("outline needs 3 points per contour and at most 4000 total".into());
        }
        let mut ring = Vec::new();
        for p in pts {
            let xy = p
                .as_array()
                .filter(|a| a.len() == 2)
                .ok_or("expected [x,y]")?;
            let mut point = [0; 2];
            for (i, c) in xy.iter().enumerate() {
                let c = c
                    .as_f64()
                    .filter(|v| (-0.001..=1.001).contains(v))
                    .ok_or("invalid outline coordinate")?;
                point[i] = (c * 10000.).round() as i64;
            }
            ring.push(point);
        }
        for (i, &a) in ring.iter().enumerate() {
            let b = ring[(i + 1) % ring.len()];
            let prev = ring[(i + ring.len() - 1) % ring.len()];
            if a == b
                || (cross(prev, a, b) == 0
                    && (prev[0] - a[0]) * (b[0] - a[0]) + (prev[1] - a[1]) * (b[1] - a[1]) > 0)
            {
                return Err("overlapping outline vertices".into());
            }
            for &(c, d, r, j) in &edges {
                if r == rings.len() && (j + 1 == i || (j == 0 && i + 1 == ring.len())) {
                    continue;
                }
                if (0..2)
                    .all(|k| a[k].min(b[k]) <= c[k].max(d[k]) && c[k].min(d[k]) <= a[k].max(b[k]))
                    && cross(a, b, c).signum() * cross(a, b, d).signum() <= 0
                    && cross(c, d, a).signum() * cross(c, d, b).signum() <= 0
                {
                    return Err("outline edges cross or touch".into());
                }
            }
            edges.push((a, b, rings.len(), i));
        }
        if let Some(outer) = rings.first() {
            if !inside(ring[0], outer) {
                return Err("expected one enclosing outer contour".into());
            }
        }
        rings.push(ring);
    }
    Ok(())
}

impl BoxParams {
    pub fn validate(&self) -> Result<(), String> {
        let pos = |n: &str, v: f64, lo: f64, hi: f64| if v.is_finite() && (lo..=hi).contains(&v) { Ok(()) } else { Err(format!("{n} must be {lo}-{hi} mm")) };
        pos("width", self.w, 10.0, 1000.0)?;
        pos("depth", self.d, 10.0, 1000.0)?;
        pos("height", self.h, 5.0, 1000.0)?;
        pos("wall", self.wall, 0.4, 20.0)?;
        pos("floor", self.floor, 0.4, 20.0)?;
        pos("corner radius", self.radius, 0.0, 200.0)?;
        pos("lid height", self.lid_h, 2.0, 200.0)?;
        pos("divider thickness", self.divider_t, 0.4, 10.0)?;
        pos("scoop radius", self.scoop, 0.0, 100.0)?;
        pos("clearance", self.clearance, 0.0, 2.0)?;
        if 2.0 * self.wall >= self.w.min(self.d) {
            return Err("walls are thicker than the box".into());
        }
        for (n, v, ok) in [("shape", &self.shape, SHAPES), ("lid", &self.lid, LIDS), ("view", &self.view, VIEWS)] {
            if !ok.contains(&v.as_str()) {
                return Err(format!("{n} must be one of {}", ok.join(", ")));
            }
        }
        check_layout(&self.layout, 0)?;
        check_outline(&self.outline, self.shape == "custom")
    }

    /// OpenSCAD literal for the layout tree (JSON arrays are valid OpenSCAD vectors).
    fn layout_scad(&self) -> String {
        serde_json::to_string(&self.layout).unwrap_or_else(|_| "[]".into())
    }
}

/// Compact OpenSCAD vector for outline points (4 decimals).
fn outline_scad(v: &Value) -> String {
    match v {
        Value::Array(items) => format!("[{}]", items.iter().map(outline_scad).collect::<Vec<_>>().join(",")),
        _ => num4(v.as_f64().unwrap_or_default()),
    }
}

fn num4(v: f64) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" { "0".into() } else { s.to_string() }
}

fn num(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" { "0".into() } else { s.to_string() }
}

/// A complete `.scad` file for the parameters (customizer-annotated).
pub fn generate(p: &BoxParams, title: &str) -> String {
    let b = |x: bool| if x { "true" } else { "false" };
    let q = |x: &str| format!("\"{x}\"");
    format!(
        "// {title}\n// Generated by Maker's Notebook Box studio. Edit the parameters below or in the studio;\n// code outside the marked block is kept.\nuse <{LIB_DIR}/mn_box.scad>\n\n{BEGIN}\n\
w = {}; // [10:1:400] width (mm)\nd = {}; // [10:1:400] depth (mm)\nh = {}; // [5:1:300] height (mm)\nwall = {}; // [0.4:0.2:6]\nfloor_t = {}; // [0.4:0.2:6] floor thickness\nradius = {}; // [0:0.5:50] corner radius\n\
shape = {}; // [rounded, sharp, circle, oval, hexagon, heart, custom]\n$mn_outline = {}; // custom outline, 0..1 of width and depth\nlid = {}; // [cap, hinged, none]\nlid_h = {}; // [2:1:60] lid height\nlayout = {};\ndivider_t = {}; // [0.4:0.1:4]\nscoop = {}; // [0:1:40] finger scoop radius\n\
dividers_in_lid = {};\nmagnets = {};\ngridfinity = {};\nlabel = {};\nclearance = {}; // [0:0.05:1]\nview = {}; // [open, closed, print]\n{END}\n\n\
mn_box(w = w, d = d, h = h, wall = wall, floor = floor_t, radius = radius, shape = shape, lid = lid, lid_h = lid_h,\n       layout = layout, divider_t = divider_t, scoop = scoop, dividers_in_lid = dividers_in_lid,\n       magnets = magnets, gridfinity = gridfinity, label = label, clearance = clearance, view = view);\n",
        num(p.w), num(p.d), num(p.h), num(p.wall), num(p.floor), num(p.radius), q(&p.shape), outline_scad(&p.outline), q(&p.lid), num(p.lid_h), p.layout_scad(),
        num(p.divider_t), num(p.scoop), b(p.dividers_in_lid), b(p.magnets), b(p.gridfinity), b(p.label), num(p.clearance), q(&p.view),
    )
}

/// Replace only the parameter block of an existing studio file, keeping the user's other code.
pub fn update(existing: &str, p: &BoxParams) -> Option<String> {
    let start = existing.find(BEGIN)?;
    let end = existing[start..].find(END)? + start + END.len();
    let fresh = generate(p, "");
    let fs = fresh.find(BEGIN)?;
    let fe = fresh[fs..].find(END)? + fs + END.len();
    Some(format!("{}{}{}", &existing[..start], &fresh[fs..fe], &existing[end..]))
}

/// Read the parameter block back (after hand edits). Unknown or malformed lines keep defaults.
pub fn parse(text: &str) -> Option<BoxParams> {
    let start = text.find(BEGIN)? + BEGIN.len();
    let end = text[start..].find(END)? + start;
    let mut p = BoxParams::default();
    for line in text[start..end].lines() {
        let code = line.split("//").next().unwrap_or("").trim().trim_end_matches(';').trim();
        let Some((k, v)) = code.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        let f = || v.parse::<f64>().ok();
        let s = || v.trim_matches('"').to_string();
        let bl = || v == "true";
        match k {
            "w" => p.w = f().unwrap_or(p.w),
            "d" => p.d = f().unwrap_or(p.d),
            "h" => p.h = f().unwrap_or(p.h),
            "wall" => p.wall = f().unwrap_or(p.wall),
            "floor_t" => p.floor = f().unwrap_or(p.floor),
            "radius" => p.radius = f().unwrap_or(p.radius),
            "shape" => p.shape = s(),
            "lid" => p.lid = s(),
            "lid_h" => p.lid_h = f().unwrap_or(p.lid_h),
            "layout" => p.layout = serde_json::from_str(v).unwrap_or(p.layout),
            "divider_t" => p.divider_t = f().unwrap_or(p.divider_t),
            "scoop" => p.scoop = f().unwrap_or(p.scoop),
            "dividers_in_lid" => p.dividers_in_lid = bl(),
            "magnets" => p.magnets = bl(),
            "gridfinity" => p.gridfinity = bl(),
            "label" => p.label = bl(),
            "clearance" => p.clearance = f().unwrap_or(p.clearance),
            "view" => p.view = s(),
            "$mn_outline" => p.outline = serde_json::from_str(v).unwrap_or(p.outline),
            _ => {}
        }
    }
    Some(p)
}

/// Install (or refresh) the bundled library into a library directory.
pub fn install(lib_root: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    let dir = lib_root.join(LIB_DIR);
    std::fs::create_dir_all(&dir)?;
    let f = dir.join("mn_box.scad");
    if std::fs::read_to_string(&f).ok().as_deref() != Some(MN_BOX_SCAD) {
        std::fs::write(&f, MN_BOX_SCAD)?;
    }
    std::fs::write(dir.join("examples.scad"), EXAMPLES_SCAD)?;
    Ok(f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn roundtrip_and_update_keep_user_code() {
        let mut p = BoxParams { w: 88.5, shape: "hexagon".into(), lid: "hinged".into(), layout: json!(["x", 0.4, [], ["y", 0.5, [], []]]), scoop: 6.0, magnets: true, ..Default::default() };
        p.validate().unwrap();
        let text = generate(&p, "Parts bin");
        assert!(text.contains("use <mn_box/mn_box.scad>") && text.contains("layout = [\"x\",0.4,[],[\"y\",0.5,[],[]]];"));
        assert_eq!(parse(&text).unwrap(), p);
        let edited = format!("{}\n// my own extra\ntranslate([0,0,40]) cube(5);\n", text.replace("w = 88.5;", "w = 120;"));
        let back = parse(&edited).unwrap();
        assert_eq!(back.w, 120.0);
        p.h = 50.0;
        let up = update(&edited, &p).unwrap();
        assert!(up.contains("cube(5)") && up.contains("h = 50;") && up.contains("w = 88.5;"));
        assert!(parse("cube(1);").is_none());
    }

    #[test]
    fn validation() {
        assert!(BoxParams { wall: 40.0, ..Default::default() }.validate().is_err());
        assert!(BoxParams { shape: "star".into(), ..Default::default() }.validate().is_err());
        assert!(BoxParams { layout: json!(["z", 0.5, [], []]), ..Default::default() }.validate().is_err());
        assert!(BoxParams { layout: json!(["x", 0.99, [], []]), ..Default::default() }.validate().is_err());
        assert!(BoxParams { w: f64::NAN, ..Default::default() }.validate().is_err());
        BoxParams::default().validate().unwrap();
        assert!(BoxParams { shape: "custom".into(), ..Default::default() }.validate().is_err(), "custom needs an outline");
        assert!(BoxParams { shape: "custom".into(), outline: json!([[0, 0], [1, 0], [2, 1]]), ..Default::default() }.validate().is_err());
        let star = BoxParams { shape: "custom".into(), outline: json!([[0.5, 0], [1, 0.4], [0.8, 1], [0.2, 1], [0, 0.4]]), ..Default::default() };
        star.validate().unwrap();
        let text = generate(&star, "pentagon");
        assert!(text.contains("$mn_outline = [[0.5,0],[1,0.4],[0.8,1],[0.2,1],[0,0.4]];"), "{text}");
        assert_eq!(parse(&text).unwrap().outline, star.outline);
    }

    #[test]
    #[ignore = "needs openscad on PATH"]
    fn nested_outline_cross_sections() {
        let d = tempfile::tempdir().unwrap();
        install(d.path()).unwrap();
        let square = |lo: f64, hi: f64| json!([[lo,lo],[hi,lo],[hi,hi],[lo,hi]]);
        let p = BoxParams {
            shape: "custom".into(),
            outline: json!([[[0,0],[1,0],[1,1],[0,1]], square(0.2,0.8), square(0.4,0.6)]),
            ..Default::default()
        };
        p.validate().unwrap();
        let generated = generate(&p, "nested");
        assert_eq!(parse(&generated).unwrap(), p);
        for (part, z) in [
            (r#"box_shell(100,100,20,shape="custom");"#, 1),
            (r#"box_lid(100,100,shape="custom");"#, 1),
            (r#"box_dividers(100,100,20,shape="custom",layout=["x",0.5,[],[]]);"#, 5),
        ] {
            // A narrow strip through the centre cuts three material segments:
            // two sides of the outer band and the island between the holes.
            let source = format!(
                "use <mn_box/mn_box.scad>\n$mn_outline={};\nintersection() {{ translate([49.9,0]) square([0.2,100]); projection(cut=true) translate([0,0,-{z}]) {part} }}",
                outline_scad(&p.outline)
            );
            let input = d.path().join("section.scad");
            let output = d.path().join("section.svg");
            std::fs::write(&input, source).unwrap();
            let render = std::process::Command::new("openscad")
                .env("OPENSCADPATH", d.path()).arg("-o").arg(&output).arg(input).output().unwrap();
            assert!(render.status.success(), "{}", String::from_utf8_lossy(&render.stderr));
            let svg = std::fs::read_to_string(&output).unwrap();
            assert_eq!(svg.matches("M ").count(), 3, "{part}: {svg}");
            std::fs::remove_file(output).unwrap();
        }
    }

    /// Render the generated file and the examples with native OpenSCAD (any version from 2021.01).
    #[test]
    #[ignore = "needs openscad on PATH"]
    fn renders_with_openscad() {
        let d = tempfile::tempdir().unwrap();
        install(d.path()).unwrap();
        for view in ["open", "closed", "print"] {
            let p = BoxParams { lid: "hinged".into(), layout: json!(["x", 0.5, [], []]), scoop: 6.0, view: view.into(), ..Default::default() };
            let f = d.path().join(format!("b-{view}.scad"));
            std::fs::write(&f, generate(&p, "t")).unwrap();
            let out = d.path().join(format!("b-{view}.stl"));
            let o = std::process::Command::new("openscad").env("OPENSCADPATH", d.path()).arg("-o").arg(&out).arg(&f).output().unwrap();
            let log = String::from_utf8_lossy(&o.stderr);
            assert!(o.status.success() && out.metadata().unwrap().len() > 1000, "{view}: {log}");
            assert!(!log.contains("not be a valid 2-manifold"), "{view}: {log}");
        }
        // A custom outline with a cross-divider: dividers must stay inside the walls.
        let p = BoxParams { shape: "custom".into(), outline: json!([[0.5, 0], [1, 0.4], [0.8, 1], [0.2, 1], [0, 0.4]]), layout: json!(["x", 0.5, [], ["y", 0.5, [], []]]), scoop: 4.0, ..Default::default() };
        let f = d.path().join("custom.scad");
        std::fs::write(&f, generate(&p, "t")).unwrap();
        let out = d.path().join("custom.stl");
        let o = std::process::Command::new("openscad").env("OPENSCADPATH", d.path()).arg("-o").arg(&out).arg(&f).output().unwrap();
        let log = String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success() && out.metadata().unwrap().len() > 1000, "custom: {log}");
        assert!(!log.contains("2-manifold"), "custom: {log}");
        let o = std::process::Command::new("openscad").arg("-o").arg(d.path().join("ex.stl")).arg(d.path().join("mn_box/examples.scad")).output().unwrap();
        assert!(!String::from_utf8_lossy(&o.stderr).contains("2-manifold"));
    }
}
