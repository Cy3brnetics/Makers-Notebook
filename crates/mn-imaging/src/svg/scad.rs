//! `svg_to_scad`: shapes to OpenSCAD `polygon()` calls (y flipped, scaled
//! to mm), beziers and arcs flattened within a tolerance. For laser cutting
//! and extruding logos.

use super::dom::Element;
use super::path::{self, Pt, M};
use crate::ctx::{num, opt_bool, opt_str, req_str, Ctx};
use serde_json::{json, Value};

const SKIP: &[&str] = &["defs", "clippath", "mask", "symbol", "marker", "pattern", "lineargradient", "radialgradient", "filter", "title", "desc", "metadata", "style"];

/// A shape as closed rings in document user units.
#[derive(Debug)]
pub struct Shape {
    pub id: Option<String>,
    pub tag: String,
    pub rings: Vec<Vec<Pt>>,
}

fn f(e: &Element, k: &str) -> f64 {
    e.attr(k).and_then(|v| v.trim().trim_end_matches("px").parse::<f64>().ok()).filter(|v| v.is_finite()).unwrap_or(0.0)
}

/// mm per user unit from the root's width/viewBox (falls back to 1).
pub fn mm_per_unit(root: &Element) -> (f64, &'static str) {
    let vb: Vec<f64> = root
        .attr("viewBox")
        .map(|v| v.split(|c: char| c.is_whitespace() || c == ',').filter_map(|x| x.parse().ok()).collect())
        .unwrap_or_default();
    let w = root.attr("width").unwrap_or("").trim();
    let unit_mm = |s: &str| -> Option<f64> {
        let (n, u) = s.split_at(s.find(|c: char| c.is_ascii_alphabetic() || c == '%').unwrap_or(s.len()));
        let n: f64 = n.trim().parse().ok()?;
        Some(match u.trim() {
            "mm" => n,
            "cm" => n * 10.0,
            "in" => n * 25.4,
            "pt" => n * 25.4 / 72.0,
            "pc" => n * 25.4 / 6.0,
            "" | "px" => n * 25.4 / 96.0,
            _ => return None,
        })
    };
    match (unit_mm(w), vb.get(2)) {
        (Some(mm), Some(&vw)) if vw > 0.0 => (mm / vw, "from width and viewBox"),
        (Some(mm), None) if !w.is_empty() => {
            let n: f64 = w.trim_end_matches(|c: char| c.is_ascii_alphabetic()).parse().unwrap_or(1.0);
            (mm / n.max(1e-9), "from width units")
        }
        _ => (1.0, "assumed 1 user unit = 1 mm (no physical width)"),
    }
}

/// Collect shapes with their absolute transforms applied.
pub fn shapes(root: &Element, tol: f64) -> Result<(Vec<Shape>, Vec<String>), String> {
    let mut out = Vec::new();
    let mut notes = Vec::new();
    fn go(e: &Element, m: M, tol: f64, out: &mut Vec<Shape>, notes: &mut Vec<String>) -> Result<(), String> {
        let tag = e.local();
        if SKIP.contains(&tag.as_str()) {
            return Ok(());
        }
        let m = match e.attr("transform") {
            Some(t) => m.then_apply(path::parse_transform(t)?),
            None => m,
        };
        let ltol = tol / m.scale();
        let rings: Vec<Vec<Pt>> = match tag.as_str() {
            "path" => {
                let segs = path::parse_path(e.attr("d").unwrap_or(""))?;
                let subs = path::flatten(&segs, ltol);
                let open = subs.iter().filter(|(_, c)| !c).count();
                if open > 0 {
                    notes.push(format!("{open} open subpath(s) in a <path> were closed"));
                }
                subs.into_iter().map(|(p, _)| p).collect()
            }
            "rect" => {
                let (x, y, w, h) = (f(e, "x"), f(e, "y"), f(e, "width"), f(e, "height"));
                if w <= 0.0 || h <= 0.0 {
                    return Ok(());
                }
                let mut rx = f(e, "rx");
                let mut ry = f(e, "ry");
                if e.attr("rx").is_none() {
                    rx = ry;
                }
                if e.attr("ry").is_none() {
                    ry = rx;
                }
                rx = rx.min(w / 2.0);
                ry = ry.min(h / 2.0);
                if rx > 0.0 && ry > 0.0 {
                    let d = format!(
                        "M{} {} H{} A{rx} {ry} 0 0 1 {} {} V{} A{rx} {ry} 0 0 1 {} {} H{} A{rx} {ry} 0 0 1 {} {} V{} A{rx} {ry} 0 0 1 {} {} Z",
                        x + rx, y, x + w - rx, x + w, y + ry, y + h - ry, x + w - rx, y + h, x + rx, x, y + h - ry, y + ry, x + rx, y
                    );
                    path::flatten(&path::parse_path(&d)?, ltol).into_iter().map(|(p, _)| p).collect()
                } else {
                    vec![vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)]]
                }
            }
            "circle" => {
                let r = f(e, "r");
                if r <= 0.0 {
                    return Ok(());
                }
                vec![path::ellipse(f(e, "cx"), f(e, "cy"), r, r, ltol)]
            }
            "ellipse" => {
                let (rx, ry) = (f(e, "rx"), f(e, "ry"));
                if rx <= 0.0 || ry <= 0.0 {
                    return Ok(());
                }
                vec![path::ellipse(f(e, "cx"), f(e, "cy"), rx, ry, ltol)]
            }
            "polygon" | "polyline" => {
                let mut lx = path::Lexer::new(e.attr("points").unwrap_or(""));
                let mut v = Vec::new();
                while let (Some(x), Some(y)) = (lx.number(), lx.number()) {
                    v.push((x, y));
                }
                if tag == "polyline" {
                    notes.push("polyline treated as closed".into());
                }
                vec![v]
            }
            "line" => {
                notes.push("<line> has no area; skipped".into());
                Vec::new()
            }
            "text" => {
                notes.push("<text> skipped (convert text to paths in your editor first)".into());
                return Ok(());
            }
            "use" | "image" => {
                notes.push(format!("<{tag}> skipped"));
                return Ok(());
            }
            _ => Vec::new(),
        };
        let rings: Vec<Vec<Pt>> = rings.into_iter().filter(|r| r.len() >= 3).map(|r| r.into_iter().map(|p| m.apply(p)).collect()).collect();
        if !rings.is_empty() {
            out.push(Shape { id: e.attr("id").map(str::to_string), tag: tag.clone(), rings });
        }
        for c in e.elements() {
            go(c, m, tol, out, notes)?;
        }
        Ok(())
    }
    go(root, M::ID, tol, &mut out, &mut notes)?;
    notes.sort();
    notes.dedup();
    Ok((out, notes))
}

pub fn svg_to_scad(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let tol_mm = num(args, "tolerance_mm", 0.05, 0.001, 5.0)?;
    let flip = opt_bool(args, "flip_y", true);
    let (norm, doc, report) = super::load_svg(ctx, rel)?;
    let (auto_scale, scale_src) = mm_per_unit(&doc.root);
    let scale = match args.get("mm_per_unit") {
        Some(_) => num(args, "mm_per_unit", 1.0, 1e-6, 1e6)?,
        None => auto_scale,
    };
    let (shapes, notes) = shapes(&doc.root, tol_mm / scale)?;
    if shapes.is_empty() {
        return Err("no closed shapes found (paths, rects, circles, ellipses, polygons)".into());
    }
    let extrude = args.get("extrude_mm").map(|_| num(args, "extrude_mm", 3.0, 0.01, 1000.0)).transpose()?;
    let mut scad = format!(
        "// Generated by Maker's Notebook from {norm}\n// scale: {} mm per SVG unit ({}), tolerance {} mm{}\n",
        path::fmt(scale, 6),
        if args.get("mm_per_unit").is_some() { "given" } else { scale_src },
        tol_mm,
        if flip { ", y flipped (SVG y points down)" } else { "" }
    );
    let module = opt_str(args, "module").unwrap_or("svg_shape");
    if !module.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) || !module.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || module.len() > 48 {
        return Err("module must be letters, digits and _".into());
    }
    scad.push_str(&format!("\nmodule {module}() {{\n"));
    let mut total_pts = 0usize;
    let (mut minx, mut miny, mut maxx, mut maxy) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for s in &shapes {
        let mut pts = Vec::new();
        let mut paths = Vec::new();
        for ring in &s.rings {
            let start = pts.len();
            for p in ring {
                let x = p.0 * scale;
                let y = if flip { -p.1 * scale } else { p.1 * scale };
                minx = minx.min(x);
                maxx = maxx.max(x);
                miny = miny.min(y);
                maxy = maxy.max(y);
                pts.push(format!("[{},{}]", path::fmt(x, 4), path::fmt(y, 4)));
            }
            paths.push(format!("[{}]", (start..pts.len()).map(|i| i.to_string()).collect::<Vec<_>>().join(",")));
        }
        total_pts += pts.len();
        if total_pts > 2_000_000 {
            return Err("too many points; raise tolerance_mm".into());
        }
        let label = s.id.as_deref().map(|i| format!(" #{}", i.replace(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-', ""))).unwrap_or_default();
        scad.push_str(&format!("  // <{}>{label}\n", s.tag));
        if s.rings.len() == 1 {
            scad.push_str(&format!("  polygon(points=[{}]);\n", pts.join(",")));
        } else {
            scad.push_str(&format!("  polygon(points=[{}], paths=[{}]);\n", pts.join(","), paths.join(",")));
        }
    }
    scad.push_str("}\n\n");
    match extrude {
        Some(h) => scad.push_str(&format!("linear_extrude(height={}) {module}();\n", path::fmt(h, 4))),
        None => scad.push_str(&format!("{module}();\n")),
    }
    let written = match opt_str(args, "output") {
        Some(out) => {
            if !out.to_ascii_lowercase().ends_with(".scad") {
                return Err("output must end in .scad".into());
            }
            Some(ctx.write_output("svg_to_scad", out, scad.as_bytes(), opt_bool(args, "overwrite", false))?)
        }
        None if scad.len() > 64 * 1024 => return Err("the OpenSCAD text is larger than 64 KB; give an \"output\" .scad path".into()),
        None => None,
    };
    Ok(json!({
        "path": norm,
        "shapes": shapes.len(),
        "points": total_pts,
        "mm_per_unit": scale,
        "bbox_mm": [path::fmt(minx, 3), path::fmt(miny, 3), path::fmt(maxx - minx, 3), path::fmt(maxy - miny, 3)],
        "notes": notes,
        "sanitized": report,
        "scad": if scad.len() <= 64 * 1024 { Value::String(scad) } else { json!("(too large to show; see the output file)") },
        "written": written,
    }))
}
