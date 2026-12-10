//! `svg_template`: a small hard-coded component library for makers. Every
//! template is generated from typed parameters, in exact millimetres
//! (`width="Wmm"`, `viewBox="0 0 W H"`).

use super::dom::esc_text;
use super::path::fmt;
use crate::ctx::{num, opt_bool, opt_str, req_str, uint, Ctx};
use serde_json::{json, Value};
use std::fmt::Write as _;

pub const KINDS: &[&str] = &["ruler", "grid_paper", "pinout", "box_diagram", "callout", "title_block", "panel"];

fn esc(s: &str) -> String {
    let mut o = String::new();
    esc_text(&s.replace('"', "'"), &mut o);
    o
}

fn label_arg(v: &Value, max: usize) -> Result<String, String> {
    let s = v.as_str().ok_or("labels must be strings")?;
    if s.chars().count() > max || s.chars().any(char::is_control) {
        return Err(format!("label {s:?} must be at most {max} characters without control characters"));
    }
    Ok(s.to_string())
}

fn doc(w: f64, h: f64, body: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}mm\" height=\"{h}mm\" viewBox=\"0 0 {w} {h}\" font-family=\"sans-serif\">\n{body}</svg>\n",
        w = fmt(w, 3),
        h = fmt(h, 3)
    )
}

const ARROW_DEFS: &str = "<defs><marker id=\"arrow\" viewBox=\"0 0 10 10\" refX=\"9\" refY=\"5\" markerWidth=\"6\" markerHeight=\"6\" orient=\"auto-start-reverse\"><path d=\"M0 0 L10 5 L0 10 Z\" fill=\"#000000\"/></marker></defs>\n";

fn ruler(a: &Value) -> Result<(String, f64, f64), String> {
    let len = num(a, "length_mm", 100.0, 10.0, 1000.0)?;
    let h = num(a, "height_mm", 12.0, 6.0, 50.0)?;
    let margin = 3.0;
    let w = len + 2.0 * margin;
    let mut b = format!("<rect x=\"0.25\" y=\"0.25\" width=\"{}\" height=\"{}\" fill=\"none\" stroke=\"#000000\" stroke-width=\"0.2\"/>\n", fmt(w - 0.5, 3), fmt(h - 0.5, 3));
    for i in 0..=(len.floor() as u32) {
        let x = margin + i as f64;
        let t = if i % 10 == 0 {
            h * 0.5
        } else if i % 5 == 0 {
            h * 0.35
        } else {
            h * 0.22
        };
        let _ = writeln!(b, "<line x1=\"{x}\" y1=\"0\" x2=\"{x}\" y2=\"{}\" stroke=\"#000000\" stroke-width=\"0.15\"/>", fmt(t, 3), x = fmt(x, 3));
        if i % 10 == 0 {
            let _ = writeln!(b, "<text x=\"{}\" y=\"{}\" font-size=\"2.5\" text-anchor=\"middle\">{}</text>", fmt(x, 3), fmt(h * 0.5 + 3.0, 3), i / 10);
        }
    }
    let _ = writeln!(b, "<text x=\"{}\" y=\"{}\" font-size=\"2\" text-anchor=\"end\">cm</text>", fmt(w - 1.0, 3), fmt(h - 1.2, 3));
    Ok((b, w, h))
}

fn grid_paper(a: &Value) -> Result<(String, f64, f64), String> {
    let w = num(a, "width_mm", 200.0, 10.0, 2000.0)?;
    let h = num(a, "height_mm", 150.0, 10.0, 2000.0)?;
    let s = num(a, "spacing_mm", 5.0, 0.5, 100.0)?;
    let major = uint(a, "major_every", 5, 1, 100)?;
    if (w / s) * (h / s) > 0.0 && (w / s + h / s) > 20_000.0 {
        return Err("too many grid lines; increase spacing_mm".into());
    }
    let mut b = String::new();
    let mut i = 0u32;
    let mut x = 0.0;
    while x <= w + 1e-9 {
        let sw = if i.is_multiple_of(major) { 0.25 } else { 0.1 };
        let _ = writeln!(b, "<line x1=\"{x}\" y1=\"0\" x2=\"{x}\" y2=\"{}\" stroke=\"#6aa0d8\" stroke-width=\"{sw}\"/>", fmt(h, 3), x = fmt(x, 3));
        i += 1;
        x = i as f64 * s;
    }
    i = 0;
    let mut y = 0.0;
    while y <= h + 1e-9 {
        let sw = if i.is_multiple_of(major) { 0.25 } else { 0.1 };
        let _ = writeln!(b, "<line x1=\"0\" y1=\"{y}\" x2=\"{}\" y2=\"{y}\" stroke=\"#6aa0d8\" stroke-width=\"{sw}\"/>", fmt(w, 3), y = fmt(y, 3));
        i += 1;
        y = i as f64 * s;
    }
    Ok((b, w, h))
}

fn pinout(a: &Value) -> Result<(String, f64, f64), String> {
    let pins = uint(a, "pins", 8, 1, 80)? as usize;
    let rows = uint(a, "rows", 1, 1, 2)? as usize;
    let pitch = num(a, "pitch_mm", 2.54, 1.0, 10.0)?;
    let labels: Vec<String> = match a.get("labels") {
        Some(Value::Array(v)) => v.iter().map(|x| label_arg(x, 24)).collect::<Result<_, _>>()?,
        Some(_) => return Err("labels must be a list".into()),
        None => Vec::new(),
    };
    if labels.len() > pins {
        return Err(format!("{} labels for {pins} pins", labels.len()));
    }
    if rows == 2 && !pins.is_multiple_of(2) {
        return Err("a 2-row header needs an even number of pins".into());
    }
    let title = a.get("title").map(|t| label_arg(t, 40)).transpose()?;
    let per_col = if rows == 2 { pins / 2 } else { pins };
    let label_w = 22.0;
    let top = if title.is_some() { 7.0 } else { 2.0 };
    let body_w = pitch * rows as f64;
    let w = label_w * 2.0 + body_w + 4.0;
    let h = top + per_col as f64 * pitch + 3.0;
    let bx = label_w + 2.0;
    let fs = (pitch * 0.7).min(2.2);
    let mut b = String::new();
    if let Some(t) = &title {
        let _ = writeln!(b, "<text x=\"{}\" y=\"4.5\" font-size=\"3\" text-anchor=\"middle\" font-weight=\"bold\">{}</text>", fmt(w / 2.0, 3), esc(t));
    }
    let _ = writeln!(
        b,
        "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"#222222\" stroke=\"#000000\" stroke-width=\"0.2\" rx=\"0.4\"/>",
        fmt(bx, 3),
        fmt(top, 3),
        fmt(body_w, 3),
        fmt(per_col as f64 * pitch, 3)
    );
    for i in 0..pins {
        // Pin numbering: 1-row top to bottom; 2-row zig-zag (1 left, 2 right, ...).
        let (col, row) = if rows == 2 { (i % 2, i / 2) } else { (0, i) };
        let cx = bx + pitch * (col as f64 + 0.5);
        let cy = top + pitch * (row as f64 + 0.5);
        let r = pitch * 0.25;
        if i == 0 {
            let _ = writeln!(b, "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"#d4af37\"/>", fmt(cx - r, 3), fmt(cy - r, 3), fmt(2.0 * r, 3), fmt(2.0 * r, 3));
        } else {
            let _ = writeln!(b, "<circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"#d4af37\"/>", fmt(cx, 3), fmt(cy, 3), fmt(r, 3));
        }
        let text = labels.get(i).map(|l| format!("{} {}", i + 1, l)).unwrap_or_else(|| (i + 1).to_string());
        let (x, anchor) = if col == 0 { (bx - 1.0, "end") } else { (bx + body_w + 1.0, "start") };
        let _ = writeln!(b, "<text x=\"{}\" y=\"{}\" font-size=\"{}\" text-anchor=\"{anchor}\">{}</text>", fmt(x, 3), fmt(cy + fs * 0.35, 3), fmt(fs, 3), esc(&text));
    }
    Ok((b, w, h))
}

fn box_diagram(a: &Value) -> Result<(String, f64, f64), String> {
    let boxes: Vec<String> = a
        .get("boxes")
        .and_then(Value::as_array)
        .ok_or("box_diagram needs \"boxes\": [labels]")?
        .iter()
        .map(|v| match v {
            Value::Object(o) => o.get("label").map(|l| label_arg(l, 40)).unwrap_or(Ok(String::new())),
            v => label_arg(v, 40),
        })
        .collect::<Result<_, _>>()?;
    if boxes.is_empty() || boxes.len() > 30 {
        return Err("1 to 30 boxes".into());
    }
    let n = boxes.len();
    let cols = uint(a, "cols", n.min(4) as u32, 1, 10)? as usize;
    let bw = num(a, "box_w_mm", 40.0, 10.0, 200.0)?;
    let bh = num(a, "box_h_mm", 16.0, 6.0, 100.0)?;
    let gap = num(a, "gap_mm", 14.0, 4.0, 100.0)?;
    let rows = n.div_ceil(cols);
    let w = cols as f64 * bw + (cols - 1) as f64 * gap + 10.0;
    let h = rows as f64 * bh + (rows - 1) as f64 * gap + 10.0;
    let centre = |i: usize| (5.0 + (i % cols) as f64 * (bw + gap) + bw / 2.0, 5.0 + (i / cols) as f64 * (bh + gap) + bh / 2.0);
    let mut edges: Vec<(usize, usize)> = Vec::new();
    if let Some(e) = a.get("edges").and_then(Value::as_array) {
        for x in e {
            let p = x.as_array().filter(|p| p.len() == 2).ok_or("edges must be [from, to] index pairs")?;
            let f = p[0].as_u64().ok_or("edge indices must be numbers")? as usize;
            let t = p[1].as_u64().ok_or("edge indices must be numbers")? as usize;
            if f >= n || t >= n || f == t {
                return Err(format!("edge [{f}, {t}] is out of range"));
            }
            edges.push((f, t));
        }
    } else if opt_bool(a, "chain", true) {
        edges = (1..n).map(|i| (i - 1, i)).collect();
    }
    let mut b = String::from(ARROW_DEFS);
    for (i, l) in boxes.iter().enumerate() {
        let (cx, cy) = centre(i);
        let _ = writeln!(
            b,
            "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"2\" fill=\"#f4f4f4\" stroke=\"#000000\" stroke-width=\"0.35\"/>",
            fmt(cx - bw / 2.0, 3),
            fmt(cy - bh / 2.0, 3),
            fmt(bw, 3),
            fmt(bh, 3)
        );
        let fs = (bh * 0.28).min(4.0);
        let _ = writeln!(b, "<text x=\"{}\" y=\"{}\" font-size=\"{}\" text-anchor=\"middle\">{}</text>", fmt(cx, 3), fmt(cy + fs * 0.35, 3), fmt(fs, 3), esc(l));
    }
    let clip = |c: (f64, f64), d: (f64, f64)| {
        let tx = if d.0.abs() > 1e-9 { (bw / 2.0) / d.0.abs() } else { f64::MAX };
        let ty = if d.1.abs() > 1e-9 { (bh / 2.0) / d.1.abs() } else { f64::MAX };
        let t = tx.min(ty);
        (c.0 + d.0 * t, c.1 + d.1 * t)
    };
    for (f, t) in edges {
        let (a0, b0) = (centre(f), centre(t));
        let d = (b0.0 - a0.0, b0.1 - a0.1);
        let p = clip(a0, d);
        let q = clip(b0, (-d.0, -d.1));
        let _ = writeln!(
            b,
            "<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke=\"#000000\" stroke-width=\"0.35\" marker-end=\"url(#arrow)\"/>",
            fmt(p.0, 3),
            fmt(p.1, 3),
            fmt(q.0, 3),
            fmt(q.1, 3)
        );
    }
    Ok((b, w, h))
}

fn pt(a: &Value, k: &str, w: f64, h: f64) -> Result<(f64, f64), String> {
    let p = a.get(k).and_then(crate::ctx::point).ok_or_else(|| format!("{k} must be [x, y] in mm"))?;
    if p.0 < 0.0 || p.1 < 0.0 || p.0 > w || p.1 > h {
        return Err(format!("{k} is outside the {w} x {h} mm canvas"));
    }
    Ok(p)
}

fn callout(a: &Value) -> Result<(String, f64, f64), String> {
    let w = num(a, "width_mm", 100.0, 10.0, 1000.0)?;
    let h = num(a, "height_mm", 60.0, 10.0, 1000.0)?;
    let target = pt(a, "target", w, h)?;
    let at = pt(a, "label_at", w, h)?;
    let text = label_arg(a.get("text").ok_or("callout needs text")?, 60)?;
    let fs = num(a, "font_size_mm", 4.0, 1.0, 30.0)?;
    let tw = text.chars().count() as f64 * fs * 0.6 + 4.0;
    let th = fs + 4.0;
    let mut b = String::from(ARROW_DEFS);
    let _ = writeln!(
        b,
        "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"1.5\" fill=\"#fff6c0\" stroke=\"#000000\" stroke-width=\"0.3\"/>",
        fmt(at.0 - tw / 2.0, 3),
        fmt(at.1 - th / 2.0, 3),
        fmt(tw, 3),
        fmt(th, 3)
    );
    let _ = writeln!(b, "<text x=\"{}\" y=\"{}\" font-size=\"{}\" text-anchor=\"middle\">{}</text>", fmt(at.0, 3), fmt(at.1 + fs * 0.35, 3), fmt(fs, 3), esc(&text));
    let start = if (target.1 - at.1).abs() > th / 2.0 { (at.0, at.1 + th / 2.0 * (target.1 - at.1).signum()) } else { (at.0 + tw / 2.0 * (target.0 - at.0).signum(), at.1) };
    let _ = writeln!(
        b,
        "<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke=\"#d01010\" stroke-width=\"0.5\" marker-end=\"url(#arrow)\"/>",
        fmt(start.0, 3),
        fmt(start.1, 3),
        fmt(target.0, 3),
        fmt(target.1, 3)
    );
    Ok((b, w, h))
}

fn title_block(a: &Value) -> Result<(String, f64, f64), String> {
    let w = num(a, "width_mm", 180.0, 60.0, 1000.0)?;
    let field = |k: &str, max: usize| -> Result<String, String> { a.get(k).map(|v| label_arg(v, max)).transpose().map(|o| o.unwrap_or_default()) };
    let title = field("title", 60)?;
    let cells = [
        ("AUTHOR", field("author", 40)?),
        ("DATE", field("date", 20)?),
        ("REV", field("revision", 10)?),
        ("SCALE", field("scale", 12)?),
        ("SHEET", field("sheet", 12)?),
    ];
    let h = 24.0;
    let mut b = format!("<rect x=\"0.25\" y=\"0.25\" width=\"{}\" height=\"{}\" fill=\"none\" stroke=\"#000000\" stroke-width=\"0.5\"/>\n", fmt(w - 0.5, 3), fmt(h - 0.5, 3));
    let _ = writeln!(b, "<line x1=\"0\" y1=\"12\" x2=\"{}\" y2=\"12\" stroke=\"#000000\" stroke-width=\"0.3\"/>", fmt(w, 3));
    let _ = writeln!(b, "<text x=\"3\" y=\"9\" font-size=\"6\" font-weight=\"bold\">{}</text>", esc(&title));
    let cw = w / cells.len() as f64;
    for (i, (k, v)) in cells.iter().enumerate() {
        let x = i as f64 * cw;
        if i > 0 {
            let _ = writeln!(b, "<line x1=\"{x}\" y1=\"12\" x2=\"{x}\" y2=\"{}\" stroke=\"#000000\" stroke-width=\"0.3\"/>", fmt(h, 3), x = fmt(x, 3));
        }
        let _ = writeln!(b, "<text x=\"{}\" y=\"15.5\" font-size=\"2.2\" fill=\"#555555\">{k}</text>", fmt(x + 1.5, 3));
        let _ = writeln!(b, "<text x=\"{}\" y=\"21\" font-size=\"3.6\">{}</text>", fmt(x + 1.5, 3), esc(v));
    }
    Ok((b, w, h))
}

fn panel(a: &Value) -> Result<(String, f64, f64, Vec<String>), String> {
    let w = num(a, "width_mm", 100.0, 5.0, 2000.0)?;
    let h = num(a, "height_mm", 60.0, 5.0, 2000.0)?;
    let r = num(a, "corner_radius_mm", 0.0, 0.0, w.min(h) / 2.0)?;
    let labels = opt_bool(a, "show_labels", true);
    let origin = crate::ctx::choice(a, "origin", "top-left", &["top-left", "bottom-left"])?;
    let mut warnings = Vec::new();
    let mut b = String::from("<g id=\"cut\" fill=\"none\" stroke=\"#ff0000\" stroke-width=\"0.1\">\n");
    let _ = writeln!(b, "<rect x=\"0\" y=\"0\" width=\"{}\" height=\"{}\" rx=\"{}\"/>", fmt(w, 3), fmt(h, 3), fmt(r, 3));
    let mut eng = String::from("<g id=\"engrave\" fill=\"#0000ff\" font-size=\"2.5\" text-anchor=\"middle\">\n");
    let holes = a.get("holes").and_then(Value::as_array).cloned().unwrap_or_default();
    if holes.len() > 500 {
        return Err("at most 500 holes".into());
    }
    for (i, hole) in holes.iter().enumerate() {
        let shape = hole.get("shape").and_then(Value::as_str).unwrap_or("circle");
        let x = num(hole, "x", 0.0, -1e4, 1e4)?;
        let y0 = num(hole, "y", 0.0, -1e4, 1e4)?;
        let y = if origin == "bottom-left" { h - y0 } else { y0 };
        let (hw, hh) = match shape {
            "circle" => {
                let d = num(hole, "d", 3.0, 0.1, 1000.0)?;
                let _ = writeln!(b, "<circle cx=\"{}\" cy=\"{}\" r=\"{}\"/>", fmt(x, 3), fmt(y, 3), fmt(d / 2.0, 4));
                (d / 2.0, d / 2.0)
            }
            "rect" => {
                let hw = num(hole, "w", 5.0, 0.1, 2000.0)?;
                let hh = num(hole, "h", 5.0, 0.1, 2000.0)?;
                let hr = num(hole, "r", 0.0, 0.0, hw.min(hh) / 2.0)?;
                let _ = writeln!(
                    b,
                    "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"{}\"/>",
                    fmt(x - hw / 2.0, 3),
                    fmt(y - hh / 2.0, 3),
                    fmt(hw, 3),
                    fmt(hh, 3),
                    fmt(hr, 3)
                );
                (hw / 2.0, hh / 2.0)
            }
            _ => return Err(format!("hole {i}: shape must be circle or rect")),
        };
        if x - hw < 0.0 || y - hh < 0.0 || x + hw > w || y + hh > h {
            warnings.push(format!("hole {i} extends past the panel edge"));
        }
        if labels {
            if let Some(l) = hole.get("label") {
                let l = label_arg(l, 24)?;
                let _ = writeln!(eng, "<text x=\"{}\" y=\"{}\">{}</text>", fmt(x, 3), fmt(y + hh + 3.0, 3), esc(&l));
            }
        }
    }
    b.push_str("</g>\n");
    eng.push_str("</g>\n");
    if labels {
        b.push_str(&eng);
    }
    Ok((b, w, h, warnings))
}

pub fn svg_template(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let kind = req_str(args, "kind")?;
    let empty = json!({});
    let p = args.get("params").unwrap_or(&empty);
    if !p.is_object() {
        return Err("\"params\" must be an object".into());
    }
    let mut warnings = Vec::new();
    let (body, w, h) = match kind {
        "ruler" => ruler(p)?,
        "grid_paper" => grid_paper(p)?,
        "pinout" => pinout(p)?,
        "box_diagram" => box_diagram(p)?,
        "callout" => callout(p)?,
        "title_block" => title_block(p)?,
        "panel" => {
            let (b, w, h, warn) = panel(p)?;
            warnings = warn;
            (b, w, h)
        }
        _ => return Err(format!("kind must be one of: {}", KINDS.join(", "))),
    };
    let svg = doc(w, h, &body);
    // Generated output goes through the same sanitizer as everything else.
    let svg = super::sanitize::clean(&svg)?;
    let written = match opt_str(args, "output") {
        Some(out) => {
            super::check_svg_out(out)?;
            Some(ctx.write_output("svg_template", out, svg.as_bytes(), opt_bool(args, "overwrite", false))?)
        }
        None => None,
    };
    Ok(json!({
        "kind": kind,
        "width_mm": w,
        "height_mm": h,
        "warnings": warnings,
        "svg": if svg.len() <= 256 * 1024 { Value::String(svg) } else { json!("(large; see output)") },
        "written": written,
    }))
}
