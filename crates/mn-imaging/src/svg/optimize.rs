//! `svg_optimize`: a hard-coded safe subset. Removes comments, metadata,
//! editor namespaces (inkscape, sodipodi), empty groups; unwraps
//! attribute-less groups; rounds numbers. The result is rendered before and
//! after and only written when the pixels match.

use super::dom::{Doc, Element, Node};
use super::path;
use crate::ctx::{opt_bool, opt_str, req_str, uint, Ctx};
use serde_json::{json, Value};

const EDITOR_PREFIXES: &[&str] = &["inkscape", "sodipodi"];
const EDITOR_NS: &[&str] = &[
    "http://www.inkscape.org/namespaces/inkscape",
    "http://sodipodi.sourceforge.net/DTD/sodipodi-0.dtd",
    "http://www.bohemiancoding.com/sketch/ns",
    "http://www.serif.com/",
    "http://ns.adobe.com/AdobeIllustrator/10.0/",
    "http://ns.adobe.com/Extensibility/1.0/",
    "http://ns.adobe.com/Graphs/1.0/",
    "http://ns.adobe.com/AdobeSVGViewerExtensions/3.0/",
];

/// Attributes whose value is a plain number list (safe to round).
const NUMERIC: &[&str] = &[
    "x", "y", "width", "height", "cx", "cy", "r", "rx", "ry", "x1", "y1", "x2", "y2", "points", "stroke-width", "fx", "fy",
];

#[derive(Default, Debug)]
pub struct Stats {
    pub comments: usize,
    pub metadata: usize,
    pub editor_nodes: usize,
    pub editor_attrs: usize,
    pub empty_groups: usize,
    pub unwrapped_groups: usize,
    pub numbers_rounded: usize,
}

/// Editor prefixes actually bound to an editor namespace in this document.
fn editor_prefixes(root: &Element) -> Vec<String> {
    let mut out = Vec::new();
    for (k, v) in &root.attrs {
        if let Some(p) = k.strip_prefix("xmlns:") {
            if EDITOR_NS.contains(&v.as_str()) || EDITOR_PREFIXES.contains(&p) {
                out.push(p.to_string());
            }
        }
    }
    for p in ["inkscape", "sodipodi"] {
        if !out.iter().any(|o| o == p) {
            out.push(p.to_string());
        }
    }
    out
}

pub fn optimize(doc: &mut Doc, decimals: usize) -> Stats {
    let mut st = Stats::default();
    let prefixes = editor_prefixes(&doc.root);
    doc.root.attrs.retain(|(k, v)| {
        let drop = k.strip_prefix("xmlns:").is_some_and(|p| prefixes.iter().any(|x| x == p)) || EDITOR_NS.contains(&v.as_str()) && k.starts_with("xmlns");
        if drop {
            st.editor_attrs += 1;
        }
        !drop
    });
    clean(&mut doc.root, &prefixes, decimals, false, &mut st);
    st
}

fn clean(e: &mut Element, prefixes: &[String], dec: usize, in_text: bool, st: &mut Stats) {
    let tag = e.local();
    let in_text = in_text || matches!(tag.as_str(), "text" | "tspan" | "textpath");
    e.attrs.retain(|(k, _)| {
        let drop = k.split_once(':').is_some_and(|(p, _)| p != "xlink" && p != "xml" && p != "xmlns" && prefixes.iter().any(|x| x == p));
        if drop {
            st.editor_attrs += 1;
        }
        !drop
    });
    if !in_text {
        for (k, v) in e.attrs.iter_mut() {
            if k == "d" {
                if let Ok(segs) = path::parse_path(v) {
                    let n = path::write_path(&segs, dec);
                    if n != *v {
                        st.numbers_rounded += 1;
                        *v = n;
                    }
                }
            } else if NUMERIC.contains(&k.as_str()) {
                let n = path::round_list(v, dec);
                if n != *v {
                    st.numbers_rounded += 1;
                    *v = n;
                }
            }
        }
    }
    let mut out: Vec<Node> = Vec::with_capacity(e.children.len());
    for c in std::mem::take(&mut e.children) {
        match c {
            Node::Comment(_) => st.comments += 1,
            Node::El(mut x) => {
                let t = x.local();
                if t == "metadata" {
                    st.metadata += 1;
                    continue;
                }
                if x.prefix().is_some_and(|p| prefixes.iter().any(|q| q == p)) {
                    st.editor_nodes += 1;
                    continue;
                }
                clean(&mut x, prefixes, dec, in_text, st);
                let only_ws = x.children.iter().all(|c| matches!(c, Node::Text(t) if t.trim().is_empty()));
                if (t == "g" || t == "defs") && only_ws && x.attr("id").is_none() {
                    st.empty_groups += 1;
                    continue;
                }
                if t == "g" && x.attrs.is_empty() {
                    st.unwrapped_groups += 1;
                    out.extend(x.children);
                    continue;
                }
                out.push(Node::El(x));
            }
            Node::Text(t) if !in_text && tag != "style" && t.trim().is_empty() => {}
            other => out.push(other),
        }
    }
    e.children = out;
}

/// Pixel agreement of two renders: (max channel difference, fraction of
/// pixels differing by more than 8, fraction differing by more than 64).
pub fn pixel_agreement(a: &image::RgbaImage, b: &image::RgbaImage) -> (u8, f64, f64) {
    if a.dimensions() != b.dimensions() {
        return (255, 1.0, 1.0);
    }
    let mut max = 0u8;
    let (mut small, mut big) = (0usize, 0usize);
    for (p, q) in a.pixels().zip(b.pixels()) {
        let d = (0..4).map(|i| p.0[i].abs_diff(q.0[i])).max().unwrap_or(0);
        max = max.max(d);
        if d > 8 {
            small += 1;
        }
        if d > 64 {
            big += 1;
        }
    }
    let n = (a.width() * a.height()).max(1) as f64;
    (max, small as f64 / n, big as f64 / n)
}

/// Renders agree when at most 0.1% of pixels differ visibly and at most
/// 0.02% differ strongly (anti-aliasing at sharp vertices can flip a pixel).
pub fn renders_match(a: &image::RgbaImage, b: &image::RgbaImage) -> bool {
    let (_, small, big) = pixel_agreement(a, b);
    small <= 0.001 && big <= 0.0002
}

pub fn svg_optimize(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let out = opt_str(args, "output").unwrap_or(rel);
    super::check_svg_out(out)?;
    let mut decimals = uint(args, "decimals", 3, 1, 8)? as usize;
    let (norm, doc, report) = super::load_svg(ctx, rel)?;
    let before_text = doc.serialize();
    let reference = super::render::render_resvg(&before_text, Some(256), None, 256)?;
    let text_note = before_text.contains("<text").then_some("text elements are kept as-is; the pixel check does not see text");
    loop {
        let mut d = doc.clone();
        let st = optimize(&mut d, decimals);
        let after = d.serialize();
        let render = super::render::render_resvg(&after, Some(reference.width()), Some(reference.height()), 256)?;
        let (max, frac, _) = pixel_agreement(&reference, &render);
        if renders_match(&reference, &render) {
            super::sanitize::sanitize_str(&after)?;
            let written = ctx.write_output("svg_optimize", out, after.as_bytes(), opt_bool(args, "overwrite", false))?;
            return Ok(json!({
                "path": norm,
                "bytes_before": before_text.len(),
                "bytes_after": after.len(),
                "saved_percent": ((1.0 - after.len() as f64 / before_text.len().max(1) as f64) * 1000.0).round() / 10.0,
                "decimals": decimals,
                "removed": {
                    "comments": st.comments, "metadata": st.metadata, "editor_elements": st.editor_nodes,
                    "editor_attributes": st.editor_attrs, "empty_groups": st.empty_groups, "unwrapped_groups": st.unwrapped_groups,
                },
                "attributes_rounded": st.numbers_rounded,
                "render_check": { "max_channel_diff": max, "differing_fraction": frac, "size": [reference.width(), reference.height()] },
                "note": text_note,
                "sanitized": report,
                "written": written,
            }));
        }
        if decimals >= 8 {
            return Err(format!("optimizing changed the rendering ({:.2}% of pixels differ); nothing written", frac * 100.0));
        }
        decimals = (decimals + 2).min(8);
    }
}
