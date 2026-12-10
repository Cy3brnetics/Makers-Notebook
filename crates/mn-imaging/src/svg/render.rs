//! Rasterize sanitized SVG with resvg (in-process, no text, no external
//! files) or rsvg-convert (full text) in a job dir.

use crate::ctx::{self, opt_bool, opt_str, req_str, uint, Ctx};
use crate::exec::{self, Tool};
use crate::load;
use image::{DynamicImage, RgbaImage};
use resvg::{tiny_skia, usvg};
use serde_json::{json, Value};

fn usvg_options() -> usvg::Options<'static> {
    let mut opt = usvg::Options { resources_dir: None, ..usvg::Options::default() };
    // Never load files referenced by <image href="...">.
    opt.image_href_resolver.resolve_string = Box::new(|_, _| None);
    opt
}

/// Parse with usvg (for sizes and bounding boxes).
pub fn usvg_tree(svg: &str) -> Result<usvg::Tree, String> {
    usvg::Tree::from_str(svg, &usvg_options()).map_err(|e| format!("SVG parse: {e}"))
}

/// Output size from the document size and requested width/height.
fn target_size(w0: f64, h0: f64, width: Option<u32>, height: Option<u32>, max_side: u32) -> Result<(u32, u32), String> {
    if !(w0 > 0.0 && h0 > 0.0) {
        return Err("SVG has no size".into());
    }
    let (w, h) = match (width, height) {
        (Some(w), Some(h)) => (w as f64, h as f64),
        (Some(w), None) => (w as f64, w as f64 * h0 / w0),
        (None, Some(h)) => (h as f64 * w0 / h0, h as f64),
        (None, None) => (w0, h0),
    };
    let s = (max_side as f64 / w.max(h)).min(1.0);
    Ok((((w * s).round() as u32).max(1), ((h * s).round() as u32).max(1)))
}

pub fn render_resvg(svg: &str, width: Option<u32>, height: Option<u32>, max_side: u32) -> Result<RgbaImage, String> {
    let tree = usvg_tree(svg)?;
    let size = tree.size();
    let (w, h) = target_size(size.width() as f64, size.height() as f64, width, height, max_side)?;
    let mut pm = tiny_skia::Pixmap::new(w, h).ok_or("cannot allocate the render target")?;
    let t = tiny_skia::Transform::from_scale(w as f32 / size.width(), h as f32 / size.height());
    resvg::render(&tree, t, &mut pm.as_mut());
    let mut img = RgbaImage::new(w, h);
    for (dst, src) in img.pixels_mut().zip(pm.pixels()) {
        let c = src.demultiply();
        *dst = image::Rgba([c.red(), c.green(), c.blue(), c.alpha()]);
    }
    Ok(img)
}

pub fn render_rsvg(ctx: &Ctx, svg: &str, width: Option<u32>, height: Option<u32>, max_side: u32) -> Result<RgbaImage, String> {
    exec::require(Tool::RsvgConvert, "rendering SVG text")?;
    // Size from usvg so the max-side cap holds whatever rsvg would pick.
    let tree = usvg_tree(svg)?;
    let (w, h) = target_size(tree.size().width() as f64, tree.size().height() as f64, width, height, max_side)?;
    let job = ctx.job_dir()?;
    std::fs::write(job.path().join("in.svg"), svg).map_err(|e| e.to_string())?;
    let args = vec![
        "-f".into(),
        "png".into(),
        "-w".into(),
        w.to_string().into(),
        "-h".into(),
        h.to_string().into(),
        "-o".into(),
        "./out.png".into(),
        "./in.svg".into(),
    ];
    let o = exec::run(ctx, Tool::RsvgConvert, &args, job.path(), None)?;
    if !o.ok() {
        return Err(format!("rsvg-convert failed: {}", o.stderr_text()));
    }
    let png = std::fs::read(job.path().join("out.png")).map_err(|e| format!("rsvg-convert output: {e}"))?;
    Ok(load::decode(ctx, &png)?.to_rgba8())
}

/// Render with the chosen back-end. Returns (image, renderer, note).
pub fn render(
    ctx: &Ctx,
    svg: &str,
    width: Option<u32>,
    height: Option<u32>,
    max_side: u32,
    renderer: &str,
) -> Result<(RgbaImage, &'static str, Option<String>), String> {
    let has_text = svg.contains("<text") || svg.contains(":text");
    let rsvg = exec::find(Tool::RsvgConvert).is_some();
    match renderer {
        "rsvg" => Ok((render_rsvg(ctx, svg, width, height, max_side)?, "rsvg-convert", None)),
        "resvg" => {
            let note = has_text.then(|| "resvg here is built without text support; text is not drawn".to_string());
            Ok((render_resvg(svg, width, height, max_side)?, "resvg", note))
        }
        _ => {
            if has_text && rsvg {
                if let Ok(img) = render_rsvg(ctx, svg, width, height, max_side) {
                    return Ok((img, "rsvg-convert", None));
                }
            }
            match render_resvg(svg, width, height, max_side) {
                Ok(img) => {
                    let note = has_text.then(|| "text is not drawn (install librsvg / rsvg-convert for text)".to_string());
                    Ok((img, "resvg", note))
                }
                Err(e) if rsvg => render_rsvg(ctx, svg, width, height, max_side)
                    .map(|i| (i, "rsvg-convert", None))
                    .map_err(|e2| format!("{e}; {e2}")),
                Err(e) => Err(e),
            }
        }
    }
}

fn size_args(args: &Value) -> Result<(Option<u32>, Option<u32>), String> {
    let w = args.get("width").map(|_| uint(args, "width", 0, 1, 8192)).transpose()?;
    let h = args.get("height").map(|_| uint(args, "height", 0, 1, 8192)).transpose()?;
    Ok((w, h))
}

fn flatten_bg(img: RgbaImage, bg: Option<&str>) -> Result<DynamicImage, String> {
    let Some(bg) = bg else { return Ok(DynamicImage::ImageRgba8(img)) };
    let c = crate::color::parse_hex(bg).ok_or("background must be #rrggbb")?;
    let mut out = image::RgbImage::new(img.width(), img.height());
    for (d, s) in out.pixels_mut().zip(img.pixels()) {
        let a = s.0[3] as u32;
        for i in 0..3 {
            d.0[i] = ((s.0[i] as u32 * a + c[i] as u32 * (255 - a)) / 255) as u8;
        }
    }
    Ok(DynamicImage::ImageRgb8(out))
}

pub fn svg_render(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let out = req_str(args, "output")?;
    let renderer = ctx::choice(args, "renderer", "auto", &["auto", "resvg", "rsvg"])?;
    let (w, h) = size_args(args)?;
    let fmt = load::OutFormat::for_output(out, None)?;
    let (norm, doc, report) = super::load_svg(ctx, rel)?;
    let (img, used, note) = render(ctx, &doc.serialize(), w, h, 8192, renderer)?;
    let bg = opt_str(args, "background").or(if fmt.supports_alpha() { None } else { Some("#ffffff") });
    let img = flatten_bg(img, bg)?;
    let bytes = load::encode(&img, fmt, 92)?;
    let written = ctx.write_output("svg_render", out, &bytes, opt_bool(args, "overwrite", false))?;
    Ok(json!({ "path": norm, "renderer": used, "width": img.width(), "height": img.height(), "written": written, "note": note, "sanitized": report }))
}

pub fn svg_preview(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let size = uint(args, "size", 512, 32, 1024)?;
    let renderer = ctx::choice(args, "renderer", "auto", &["auto", "resvg", "rsvg"])?;
    let (norm, doc, report) = super::load_svg(ctx, rel)?;
    let (img, used, note) = render(ctx, &doc.serialize(), None, None, size, renderer)?;
    // Upscale small drawings to the requested size.
    let img = if img.width().max(img.height()) < size {
        let tree = usvg_tree(&doc.serialize())?;
        let s = tree.size();
        let k = size as f64 / s.width().max(s.height()) as f64;
        render(ctx, &doc.serialize(), Some((s.width() as f64 * k).round() as u32), None, size, renderer)?.0
    } else {
        img
    };
    let img = flatten_bg(img, opt_str(args, "background"))?;
    let (b64, w, h) = load::preview_b64(&img, size, ctx.limits.max_inline_bytes)?;
    Ok(json!({ "path": norm, "renderer": used, "width": w, "height": h, "png_base64": b64, "note": note, "sanitized": report }))
}
