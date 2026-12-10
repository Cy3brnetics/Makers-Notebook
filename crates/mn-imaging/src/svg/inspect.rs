//! `svg_inspect`: a structural summary a small model can reason about.

use super::dom::{Doc, Element};
use crate::ctx::{add_untrusted, req_str, uint, Ctx};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

/// width / height / viewBox / unit summary of the root.
pub fn size_info(doc: &Doc) -> Value {
    let r = &doc.root;
    let unit = |v: Option<&str>| {
        v.map(|s| s.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == '-').to_string()).unwrap_or_default()
    };
    json!({
        "width": r.attr("width"),
        "height": r.attr("height"),
        "viewBox": r.attr("viewBox"),
        "units": unit(r.attr("width")),
    })
}

/// fill / stroke from presentation attributes or the style attribute.
pub fn style_prop(e: &Element, prop: &str) -> Option<String> {
    if let Some(st) = e.attr("style") {
        for decl in st.split(';') {
            if let Some((k, v)) = decl.split_once(':') {
                if k.trim().eq_ignore_ascii_case(prop) {
                    return Some(v.trim().to_string());
                }
            }
        }
    }
    e.attr(prop).map(str::to_string)
}

const SHAPES: &[&str] = &["path", "rect", "circle", "ellipse", "line", "polyline", "polygon", "text", "image", "use", "g"];

pub fn svg_inspect(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let limit = uint(args, "max_elements", 150, 1, 1000)? as usize;
    let (norm, doc, report) = super::load_svg(ctx, rel)?;
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut total = 0usize;
    let mut texts = Vec::new();
    doc.root.walk(&mut |e| {
        total += 1;
        *counts.entry(e.local()).or_default() += 1;
        if matches!(e.local().as_str(), "text" | "title" | "desc") {
            let t = e.text();
            let t = t.trim();
            if !t.is_empty() {
                texts.push(json!({ "source": format!("<{}>{}", e.local(), e.attr("id").map(|i| format!(" #{i}")).unwrap_or_default()), "text": t.chars().take(2000).collect::<String>() }));
            }
        }
    });
    let serialized = doc.serialize();
    let tree = super::render::usvg_tree(&serialized).ok();
    let mut elements = Vec::new();
    let mut truncated = false;
    doc.root.walk(&mut |e| {
        let tag = e.local();
        if !SHAPES.contains(&tag.as_str()) {
            return;
        }
        if elements.len() >= limit {
            truncated = true;
            return;
        }
        let mut m = Map::new();
        m.insert("tag".into(), json!(tag));
        for k in ["id", "class", "transform"] {
            if let Some(v) = e.attr(k) {
                m.insert(k.into(), json!(v));
            }
        }
        for k in ["fill", "stroke", "stroke-width", "opacity"] {
            if let Some(v) = style_prop(e, k) {
                m.insert(k.into(), json!(v));
            }
        }
        match tag.as_str() {
            "rect" => geom(&mut m, e, &["x", "y", "width", "height", "rx"]),
            "circle" => geom(&mut m, e, &["cx", "cy", "r"]),
            "ellipse" => geom(&mut m, e, &["cx", "cy", "rx", "ry"]),
            "line" => geom(&mut m, e, &["x1", "y1", "x2", "y2"]),
            "path" => {
                if let Some(d) = e.attr("d") {
                    m.insert("d_length".into(), json!(d.len()));
                    if let Ok(segs) = super::path::parse_path(d) {
                        m.insert("segments".into(), json!(segs.len()));
                        m.insert("subpaths".into(), json!(segs.iter().filter(|s| s.cmd.eq_ignore_ascii_case(&b'M')).count()));
                    }
                }
            }
            "polyline" | "polygon" => {
                if let Some(p) = e.attr("points") {
                    let mut lx = super::path::Lexer::new(p);
                    let mut n = 0;
                    while lx.number().is_some() {
                        n += 1;
                    }
                    m.insert("points".into(), json!(n / 2));
                }
            }
            "g" => {
                m.insert("children".into(), json!(e.elements().count()));
            }
            "text" => {
                geom(&mut m, e, &["x", "y"]);
                m.insert("text".into(), json!("(in untrusted_text)"));
            }
            _ => {}
        }
        if let (Some(t), Some(id)) = (&tree, e.attr("id")) {
            if let Some(b) = t.node_by_id(id).and_then(|n| n.abs_bounding_box()) {
                m.insert("bbox".into(), json!(user_bbox(&doc, t, b)));
            }
        }
        elements.push(Value::Object(m));
    });
    let bbox = tree.as_ref().and_then(|t| t.root().abs_bounding_box().map(|b| json!(user_bbox(&doc, t, b))));
    let mut out = json!({
        "path": norm,
        "size": size_info(&doc),
        "rendered_size": tree.as_ref().map(|t| json!([r2(t.size().width()), r2(t.size().height())])),
        "content_bbox": bbox,
        "total_nodes": total,
        "element_counts": counts,
        "path_count": counts.get("path").copied().unwrap_or(0),
        "elements": elements,
        "elements_truncated": truncated,
        "bbox_note": "bbox [x, y, w, h] in viewBox user units, only for elements with an id",
        "sanitized": report,
        "bytes": serialized.len(),
    });
    add_untrusted(&mut out, texts);
    Ok(out)
}

/// Map a usvg canvas-space rect back to the root's user units (undoes the
/// viewBox -> width/height transform, preserveAspectRatio xMidYMid meet).
pub fn user_bbox(doc: &Doc, tree: &resvg::usvg::Tree, b: resvg::usvg::Rect) -> [f64; 4] {
    let vb: Vec<f64> = doc
        .root
        .attr("viewBox")
        .map(|v| v.split(|c: char| c.is_whitespace() || c == ',').filter_map(|x| x.parse().ok()).collect())
        .unwrap_or_default();
    let (w, h) = (tree.size().width() as f64, tree.size().height() as f64);
    let (s, tx, ty) = match vb.as_slice() {
        [vx, vy, vw, vh] if *vw > 0.0 && *vh > 0.0 => {
            let s = (w / vw).min(h / vh);
            (s, (w - vw * s) / 2.0 - vx * s, (h - vh * s) / 2.0 - vy * s)
        }
        _ => (1.0, 0.0, 0.0),
    };
    let f = |v: f64| (v * 100.0).round() / 100.0;
    [f((b.x() as f64 - tx) / s), f((b.y() as f64 - ty) / s), f(b.width() as f64 / s), f(b.height() as f64 / s)]
}

fn r2(v: f32) -> f64 {
    (v as f64 * 100.0).round() / 100.0
}

fn geom(m: &mut Map<String, Value>, e: &Element, keys: &[&str]) {
    for k in keys {
        if let Some(v) = e.attr(k) {
            m.insert((*k).into(), json!(v));
        }
    }
}
