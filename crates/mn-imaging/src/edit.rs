//! State-changing image tools. Each reads a policy-checked input, works
//! in-process (or in a sandboxed job dir for CLI back-ends) and writes a
//! new file to a policy-checked output path (`overwrite: true` to replace).

use crate::color::{self, Rgb};
use crate::ctx::{self, num, opt_bool, opt_str, req_str, uint, Ctx};
use crate::draw;
use crate::exec::{self, Tool};
use crate::exif;
use crate::load::{self, Kind, OutFormat};
use image::{imageops::FilterType, DynamicImage, GenericImageView, Rgba, RgbaImage};
use serde_json::{json, Value};
use std::ffi::OsString;

/// Encode `img` for the `output` argument and write it.
fn save(ctx: &Ctx, args: &Value, tool: &str, img: &DynamicImage) -> Result<Value, String> {
    let out = req_str(args, "output")?;
    let fmt = OutFormat::for_output(out, opt_str(args, "format"))?;
    let q = uint(args, "quality", 90, 1, 100)? as u8;
    load::check_pixels(ctx, img.width(), img.height())?;
    let bytes = load::encode(img, fmt, q)?;
    let mut w = ctx.write_output(tool, out, &bytes, opt_bool(args, "overwrite", false))?;
    w["width"] = json!(img.width());
    w["height"] = json!(img.height());
    Ok(w)
}

fn done(norm: &str, written: Value, extra: Value) -> Value {
    let mut v = json!({ "path": norm, "written": written });
    if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
        for (k, x) in e {
            o.insert(k.clone(), x.clone());
        }
    }
    v
}

/// Decode in-process, or through ImageMagick (strict policy, explicit coder)
/// for formats such as HEIC, AVIF, PSD, ICO.
pub fn decode_any(ctx: &Ctx, bytes: &[u8]) -> Result<(DynamicImage, &'static str), String> {
    let kind = load::sniff(bytes);
    if kind.image_format().is_some() {
        return Ok((load::decode(ctx, bytes)?, "in-process"));
    }
    match kind {
        Kind::Svg => Err("this is an SVG; use svg_render".into()),
        Kind::Pdf => Err("this is a PDF; use pdf_page_to_image".into()),
        k if k.is_video() => Err("this is a video; use video_frame".into()),
        k => {
            let coder = k.magick_coder().ok_or("unrecognised image format")?;
            exec::require(Tool::Magick, &format!("reading {}", k.name()))?;
            let job = ctx.job_dir()?;
            let name = format!("in.{}", k.ext());
            std::fs::write(job.path().join(&name), bytes).map_err(|e| e.to_string())?;
            let mut args = exec::magick_limit_args();
            args.push(OsString::from(format!("{coder}:./{name}[0]")));
            args.extend(exec::os(&["-strip", "png:./out.png"]));
            let o = exec::run(ctx, Tool::Magick, &args, job.path(), None)?;
            if !o.ok() {
                return Err(format!("ImageMagick could not read {}: {}", k.name(), o.stderr_text()));
            }
            let png = std::fs::read(job.path().join("out.png")).map_err(|e| format!("ImageMagick output: {e}"))?;
            Ok((load::decode(ctx, &png)?, "imagemagick"))
        }
    }
}

pub fn image_convert(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let (norm, bytes) = ctx.read_input(rel)?;
    let (img, via) = decode_any(ctx, &bytes).map_err(|e| format!("{norm}: {e}"))?;
    let w = save(ctx, args, "image_convert", &img)?;
    Ok(done(&norm, w, json!({ "from": load::sniff(&bytes).name(), "decoder": via })))
}

pub fn image_resize(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let mode = ctx::choice(args, "mode", "fit", &["fit", "fill", "exact"])?;
    let filter = match ctx::choice(args, "filter", "lanczos", &["lanczos", "triangle", "nearest", "catmullrom"])? {
        "triangle" => FilterType::Triangle,
        "nearest" => FilterType::Nearest,
        "catmullrom" => FilterType::CatmullRom,
        _ => FilterType::Lanczos3,
    };
    let (norm, _, img) = load::open(ctx, rel)?;
    let (w0, h0) = img.dimensions();
    let pct = args.get("percent").map(|_| num(args, "percent", 100.0, 1.0, 1000.0)).transpose()?;
    let (w, h) = match pct {
        Some(p) => (((w0 as f64 * p / 100.0).round() as u32).max(1), ((h0 as f64 * p / 100.0).round() as u32).max(1)),
        None => {
            let w = args.get("width").map(|_| uint(args, "width", 0, 1, ctx.limits.max_side)).transpose()?;
            let h = args.get("height").map(|_| uint(args, "height", 0, 1, ctx.limits.max_side)).transpose()?;
            match (w, h) {
                (Some(w), Some(h)) => (w, h),
                (Some(w), None) => (w, ((h0 as f64 * w as f64 / w0 as f64).round() as u32).max(1)),
                (None, Some(h)) => (((w0 as f64 * h as f64 / h0 as f64).round() as u32).max(1), h),
                (None, None) => return Err("give width and/or height, or percent".into()),
            }
        }
    };
    load::check_pixels(ctx, w, h)?;
    let out = match mode {
        "exact" => img.resize_exact(w, h, filter),
        "fill" => img.resize_to_fill(w, h, filter),
        _ => img.resize(w, h, filter),
    };
    let wr = save(ctx, args, "image_resize", &out)?;
    Ok(done(&norm, wr, json!({ "from": [w0, h0], "to": [out.width(), out.height()], "mode": mode })))
}

pub fn image_crop(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let (norm, _, img) = load::open(ctx, rel)?;
    let (x, y, w, h) = crate::see::region(args, img.width(), img.height())?.ok_or("give \"box\" {x,y,w,h}, \"box_pct\" or \"cell\"")?;
    let out = img.crop_imm(x, y, w, h);
    let wr = save(ctx, args, "image_crop", &out)?;
    Ok(done(&norm, wr, json!({ "box": { "x": x, "y": y, "w": w, "h": h } })))
}

fn bg_colour(args: &Value, alpha_ok: bool) -> Result<Rgba<u8>, String> {
    match opt_str(args, "background") {
        Some(h) => {
            let c = color::parse_hex(h).ok_or("background must be #rrggbb")?;
            Ok(Rgba([c[0], c[1], c[2], 255]))
        }
        None if alpha_ok => Ok(Rgba([0, 0, 0, 0])),
        None => Ok(Rgba([255, 255, 255, 255])),
    }
}

/// Bilinear rotation by any angle, canvas expanded to fit.
pub fn rotate_any(img: &RgbaImage, deg: f64, bg: Rgba<u8>) -> RgbaImage {
    let (w, h) = (img.width() as f64, img.height() as f64);
    let r = deg.to_radians();
    let (c, s) = (r.cos(), r.sin());
    let nw = (w * c.abs() + h * s.abs()).ceil() as u32;
    let nh = (w * s.abs() + h * c.abs()).ceil() as u32;
    let mut out = RgbaImage::from_pixel(nw.max(1), nh.max(1), bg);
    let (cx, cy) = (w / 2.0, h / 2.0);
    let (ncx, ncy) = (nw as f64 / 2.0, nh as f64 / 2.0);
    for (x, y, p) in out.enumerate_pixels_mut() {
        let dx = x as f64 + 0.5 - ncx;
        let dy = y as f64 + 0.5 - ncy;
        // Inverse rotation (clockwise positive in image coordinates).
        let sx = c * dx + s * dy + cx - 0.5;
        let sy = -s * dx + c * dy + cy - 0.5;
        if sx < -0.5 || sy < -0.5 || sx > w - 0.5 || sy > h - 0.5 {
            continue;
        }
        let x0 = sx.floor().clamp(0.0, w - 1.0) as u32;
        let y0 = sy.floor().clamp(0.0, h - 1.0) as u32;
        let x1 = (x0 + 1).min(img.width() - 1);
        let y1 = (y0 + 1).min(img.height() - 1);
        let fx = (sx - x0 as f64).clamp(0.0, 1.0);
        let fy = (sy - y0 as f64).clamp(0.0, 1.0);
        let q = |xx, yy| img.get_pixel(xx, yy).0;
        let (a, b, cc, d) = (q(x0, y0), q(x1, y0), q(x0, y1), q(x1, y1));
        let mut v = [0u8; 4];
        for i in 0..4 {
            let top = a[i] as f64 * (1.0 - fx) + b[i] as f64 * fx;
            let bot = cc[i] as f64 * (1.0 - fx) + d[i] as f64 * fx;
            v[i] = (top * (1.0 - fy) + bot * fy).round() as u8;
        }
        *p = Rgba(v);
    }
    out
}

pub fn image_rotate(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let deg = num(args, "degrees", 0.0, -360.0, 360.0)?;
    let auto = opt_bool(args, "auto_orient", false);
    let (norm, bytes) = ctx.read_input(rel)?;
    let (mut img, orient) = load::decode_with_orientation(ctx, &bytes)?;
    if auto {
        load::apply_orientation(&mut img, orient);
    }
    let d = deg.rem_euclid(360.0);
    let out = if (d - 90.0).abs() < 1e-9 {
        img.rotate90()
    } else if (d - 180.0).abs() < 1e-9 {
        img.rotate180()
    } else if (d - 270.0).abs() < 1e-9 {
        img.rotate270()
    } else if d.abs() < 1e-9 {
        img
    } else {
        let fmt = OutFormat::for_output(req_str(args, "output")?, opt_str(args, "format"))?;
        let bg = bg_colour(args, fmt.supports_alpha())?;
        let r = rotate_any(&img.to_rgba8(), d, bg);
        load::check_pixels(ctx, r.width(), r.height())?;
        DynamicImage::ImageRgba8(r)
    };
    if !auto && deg == 0.0 {
        return Err("give degrees (clockwise) and/or auto_orient: true".into());
    }
    let wr = save(ctx, args, "image_rotate", &out)?;
    Ok(done(&norm, wr, json!({ "degrees_clockwise": deg, "exif_orientation_applied": if auto { Some(orient) } else { None } })))
}

pub fn image_flip(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let dir = ctx::choice(args, "direction", "horizontal", &["horizontal", "vertical"])?;
    let (norm, _, img) = load::open(ctx, rel)?;
    let out = if dir == "horizontal" { img.fliph() } else { img.flipv() };
    let wr = save(ctx, args, "image_flip", &out)?;
    Ok(done(&norm, wr, json!({ "direction": dir })))
}

pub const ADJUST_OPS: &[&str] =
    &["brightness", "contrast", "gamma", "saturation", "levels", "grayscale", "threshold", "invert", "sharpen", "blur", "denoise", "hue"];

fn median3(img: &RgbaImage) -> RgbaImage {
    let (w, h) = img.dimensions();
    let mut out = img.clone();
    for y in 0..h {
        for x in 0..w {
            let mut ch = [[0u8; 9]; 3];
            let mut n = 0;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let xx = (x as i32 + dx).clamp(0, w as i32 - 1) as u32;
                    let yy = (y as i32 + dy).clamp(0, h as i32 - 1) as u32;
                    let p = img.get_pixel(xx, yy);
                    for c in 0..3 {
                        ch[c][n] = p.0[c];
                    }
                    n += 1;
                }
            }
            let p = out.get_pixel_mut(x, y);
            for c in 0..3 {
                ch[c].sort_unstable();
                p.0[c] = ch[c][4];
            }
        }
    }
    out
}

fn map_rgb(img: &mut RgbaImage, f: impl Fn(u8) -> u8) {
    let lut: Vec<u8> = (0..=255u8).map(&f).collect();
    for p in img.pixels_mut() {
        for c in 0..3 {
            p.0[c] = lut[p.0[c] as usize];
        }
    }
}

pub fn apply_adjust(img: DynamicImage, ops: &[Value]) -> Result<(DynamicImage, Vec<String>), String> {
    let mut cur = img;
    let mut done = Vec::new();
    for op in ops {
        let name = op.get("op").and_then(Value::as_str).ok_or("each op needs \"op\"")?;
        let v = |d: f64, lo: f64, hi: f64| num(op, "value", d, lo, hi);
        cur = match name {
            "brightness" => cur.brighten((v(10.0, -100.0, 100.0)? * 2.55).round() as i32),
            "contrast" => cur.adjust_contrast(v(10.0, -100.0, 100.0)? as f32),
            "hue" => cur.huerotate(v(0.0, -180.0, 180.0)? as i32),
            "gamma" => {
                let g = v(1.0, 0.1, 5.0)?;
                let mut r = cur.to_rgba8();
                map_rgb(&mut r, |c| ((c as f64 / 255.0).powf(1.0 / g) * 255.0).round() as u8);
                DynamicImage::ImageRgba8(r)
            }
            "saturation" => {
                let s = v(1.2, 0.0, 4.0)?;
                let mut r = cur.to_rgba8();
                for p in r.pixels_mut() {
                    let l = 0.299 * p.0[0] as f64 + 0.587 * p.0[1] as f64 + 0.114 * p.0[2] as f64;
                    for ch in p.0.iter_mut().take(3) {
                        *ch = (l + (*ch as f64 - l) * s).round().clamp(0.0, 255.0) as u8;
                    }
                }
                DynamicImage::ImageRgba8(r)
            }
            "levels" => {
                let lo = num(op, "black", 0.0, 0.0, 254.0)?;
                let hi = num(op, "white", 255.0, 1.0, 255.0)?;
                if hi <= lo {
                    return Err("levels: white must be above black".into());
                }
                let mut r = cur.to_rgba8();
                map_rgb(&mut r, |c| (((c as f64 - lo) / (hi - lo)) * 255.0).round().clamp(0.0, 255.0) as u8);
                DynamicImage::ImageRgba8(r)
            }
            "grayscale" => {
                let a = cur.to_luma_alpha8();
                DynamicImage::ImageLumaA8(a)
            }
            "threshold" => {
                let t = v(128.0, 0.0, 255.0)?;
                let mut r = cur.to_rgba8();
                for p in r.pixels_mut() {
                    let l = 0.299 * p.0[0] as f64 + 0.587 * p.0[1] as f64 + 0.114 * p.0[2] as f64;
                    let b = if l >= t { 255 } else { 0 };
                    p.0[0] = b;
                    p.0[1] = b;
                    p.0[2] = b;
                }
                DynamicImage::ImageRgba8(r)
            }
            "invert" => {
                let mut c = cur;
                c.invert();
                c
            }
            "sharpen" => cur.unsharpen(v(1.0, 0.1, 10.0)? as f32, 2),
            "blur" => cur.blur(v(1.5, 0.1, 30.0)? as f32),
            "denoise" => DynamicImage::ImageRgba8(median3(&cur.to_rgba8())),
            _ => return Err(format!("unknown op {name:?}; use one of: {}", ADJUST_OPS.join(", "))),
        };
        done.push(name.to_string());
    }
    Ok((cur, done))
}

pub fn image_adjust(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let ops = args.get("ops").and_then(Value::as_array).ok_or("\"ops\" must be a list of {op, value}")?;
    if ops.is_empty() || ops.len() > 20 {
        return Err("give 1 to 20 ops".into());
    }
    let (norm, _, img) = load::open(ctx, rel)?;
    let (out, applied) = apply_adjust(img, ops)?;
    let wr = save(ctx, args, "image_adjust", &out)?;
    Ok(done(&norm, wr, json!({ "applied": applied })))
}

fn colour_arg(o: &Value, d: &str) -> Result<Rgba<u8>, String> {
    let n = o.get("color").and_then(Value::as_str).unwrap_or(d);
    draw::named_colour(n).ok_or_else(|| format!("color must be one of: {}", draw::COLOURS.join(", ")))
}

pub fn image_annotate(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let shapes = args.get("shapes").and_then(Value::as_array).ok_or("\"shapes\" must be a list")?;
    if shapes.is_empty() || shapes.len() > 200 {
        return Err("give 1 to 200 shapes".into());
    }
    let (norm, _, img) = load::open(ctx, rel)?;
    let mut c = img.to_rgba8();
    let (w, h) = c.dimensions();
    let auto_w = (w.max(h) as f64 / 300.0).clamp(2.0, 12.0);
    let auto_scale = ((w.max(h) / 400) as f64).clamp(1.0, 8.0);
    let mut drawn = 0;
    for s in shapes {
        let ty = s.get("type").and_then(Value::as_str).ok_or("each shape needs \"type\"")?;
        let col = colour_arg(s, "red")?;
        let lw = num(s, "width", auto_w, 1.0, 50.0)?;
        let p = |k: &str| -> Result<f64, String> { num(s, k, f64::NAN, -1e5, 1e5).and_then(|v| if v.is_nan() { Err(format!("{ty} needs {k}")) } else { Ok(v) }) };
        let text_of = || -> Result<String, String> {
            let t = s.get("text").and_then(Value::as_str).ok_or(format!("{ty} needs text"))?;
            if t.chars().count() > 80 || t.chars().any(char::is_control) {
                return Err("text must be at most 80 characters".into());
            }
            Ok(t.to_string())
        };
        match ty {
            "rect" => draw::rect(&mut c, p("x")?, p("y")?, p("w")?, p("h")?, lw, col),
            "circle" => draw::circle(&mut c, p("cx")?, p("cy")?, p("r")?, lw, col),
            "line" | "arrow" => {
                let from = ctx::req_point(s, "from")?;
                let to = ctx::req_point(s, "to")?;
                if ty == "arrow" {
                    draw::arrow(&mut c, from, to, lw, col);
                } else {
                    draw::line(&mut c, from, to, lw, col);
                }
            }
            "cross" => {
                let (x, y, r) = (p("x")?, p("y")?, num(s, "r", auto_w * 4.0, 1.0, 1000.0)?);
                draw::line(&mut c, (x - r, y - r), (x + r, y + r), lw, col);
                draw::line(&mut c, (x - r, y + r), (x + r, y - r), lw, col);
            }
            "text" | "label" => {
                let t = text_of()?;
                let sc = num(s, "scale", auto_scale, 1.0, 16.0)? as u32;
                let (x, y) = (p("x")?.round() as i64, p("y")?.round() as i64);
                if ty == "label" {
                    draw::label(&mut c, x, y, &t, sc, draw::contrast_for(col), col);
                } else {
                    draw::text(&mut c, x, y, &t, sc, col);
                }
            }
            _ => return Err(format!("shape type {ty:?}: use rect, circle, line, arrow, cross, text or label")),
        }
        drawn += 1;
    }
    let wr = save(ctx, args, "image_annotate", &DynamicImage::ImageRgba8(c))?;
    Ok(done(&norm, wr, json!({ "shapes_drawn": drawn, "font": "built-in 5x7 bitmap (ASCII, shown upper-case)" })))
}

pub fn image_strip_metadata(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let out = req_str(args, "output")?;
    let keep_icc = opt_bool(args, "keep_icc", true);
    let (norm, bytes) = ctx.read_input(rel)?;
    let kind = load::sniff(&bytes);
    let meta = exif::read(&bytes, kind);
    let out_kind_ok = |want: &[&str]| {
        let ext = std::path::Path::new(out).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        want.contains(&ext.as_str())
    };
    let (data, removed, method) = match kind {
        Kind::Png if out_kind_ok(&["png"]) => {
            let (d, r) = exif::strip_png(&bytes, keep_icc).ok_or("malformed PNG")?;
            (d, r, "lossless (chunks removed)")
        }
        Kind::Jpeg if out_kind_ok(&["jpg", "jpeg"]) => {
            let (d, r) = exif::strip_jpeg(&bytes, keep_icc).ok_or("malformed JPEG")?;
            (d, r, "lossless (segments removed)")
        }
        _ => {
            let img = load::decode(ctx, &bytes)?;
            let fmt = OutFormat::for_output(out, None)?;
            (load::encode(&img, fmt, 95)?, vec!["all (re-encoded)".to_string()], "re-encoded")
        }
    };
    // Lossless output must still decode.
    load::decode(ctx, &data).map_err(|e| format!("internal: stripped file does not decode: {e}"))?;
    let wr = ctx.write_output("image_strip_metadata", out, &data, opt_bool(args, "overwrite", false))?;
    let warn = meta.orientation.filter(|o| *o != 1 && method != "re-encoded").map(|o| {
        format!("the EXIF orientation ({o}) was removed, so viewers may show the image rotated; run image_rotate with auto_orient first if needed")
    });
    Ok(done(&norm, wr, json!({ "method": method, "removed": removed, "had_gps": meta.gps_present, "warning": warn })))
}

pub fn image_optimize(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let out = req_str(args, "output")?;
    let q = uint(args, "quality", 85, 30, 100)? as u8;
    let (norm, bytes) = ctx.read_input(rel)?;
    let kind = load::sniff(&bytes);
    let img = load::decode(ctx, &bytes)?;
    let fmt = OutFormat::for_output(out, opt_str(args, "format"))?;
    // Drop channels that carry nothing.
    let rgba = img.to_rgba8();
    let opaque = rgba.pixels().all(|p| p.0[3] == 255);
    let gray = rgba.pixels().all(|p| p.0[0] == p.0[1] && p.0[1] == p.0[2]);
    let reduced = match (opaque, gray) {
        (true, true) => DynamicImage::ImageLuma8(img.to_luma8()),
        (true, false) => DynamicImage::ImageRgb8(img.to_rgb8()),
        (false, true) => DynamicImage::ImageLumaA8(img.to_luma_alpha8()),
        (false, false) => DynamicImage::ImageRgba8(rgba),
    };
    let mut data = load::encode(&reduced, fmt, q)?;
    let mut method = format!("re-encoded as {fmt:?}");
    // Same format and a lossless strip is smaller: keep the original pixels.
    let stripped = match (kind, fmt) {
        (Kind::Png, OutFormat::Png) => exif::strip_png(&bytes, true).map(|s| s.0),
        (Kind::Jpeg, OutFormat::Jpeg) if args.get("quality").is_none() => exif::strip_jpeg(&bytes, true).map(|s| s.0),
        _ => None,
    };
    if let Some(s) = stripped {
        if s.len() <= data.len() {
            data = s;
            method = "original pixels kept, metadata stripped (re-encoding was not smaller)".into();
        }
    }
    let wr = ctx.write_output("image_optimize", out, &data, opt_bool(args, "overwrite", false))?;
    Ok(done(
        &norm,
        wr,
        json!({
            "bytes_before": bytes.len(),
            "bytes_after": data.len(),
            "saved_percent": ((1.0 - data.len() as f64 / bytes.len().max(1) as f64) * 1000.0).round() / 10.0,
            "method": method,
        }),
    ))
}

pub fn image_montage(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let inputs = args.get("inputs").and_then(Value::as_array).ok_or("\"inputs\" must be a list of paths")?;
    if inputs.len() < 2 || inputs.len() > 36 {
        return Err("give 2 to 36 inputs".into());
    }
    let tile = uint(args, "tile_px", 256, 32, 1024)?;
    let n = inputs.len() as u32;
    let cols = uint(args, "cols", (n as f64).sqrt().ceil() as u32, 1, 12)?;
    let gap = uint(args, "gap_px", 8, 0, 64)?;
    let labels = opt_bool(args, "labels", true);
    let bg = bg_colour(args, false)?;
    let rows = n.div_ceil(cols);
    let label_h = if labels { 7 * 2 + 6 } else { 0 };
    let cw = tile + gap;
    let ch = tile + label_h + gap;
    let (w, h) = (cols * cw + gap, rows * ch + gap);
    load::check_pixels(ctx, w, h)?;
    let mut canvas = RgbaImage::from_pixel(w, h, bg);
    let mut names = Vec::new();
    for (i, v) in inputs.iter().enumerate() {
        let rel = v.as_str().ok_or("inputs must be strings")?;
        let (norm, _, img) = load::open(ctx, rel)?;
        let t = img.resize(tile, tile, FilterType::Triangle).to_rgba8();
        let (c, r) = (i as u32 % cols, i as u32 / cols);
        let x0 = gap + c * cw + (tile - t.width()) / 2;
        let y0 = gap + r * ch + (tile - t.height()) / 2;
        image::imageops::overlay(&mut canvas, &t, x0 as i64, y0 as i64);
        if labels {
            let name = std::path::Path::new(&norm).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            let max_chars = (tile / 12) as usize;
            let short: String = name.chars().take(max_chars).collect();
            draw::text(&mut canvas, (gap + c * cw) as i64, (gap + r * ch + tile + 3) as i64, &short, 2, draw::contrast_for(bg));
        }
        names.push(norm);
    }
    let wr = save(ctx, args, "image_montage", &DynamicImage::ImageRgba8(canvas))?;
    Ok(json!({ "inputs": names, "cols": cols, "rows": rows, "written": wr }))
}

pub fn image_remove_background(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let out = req_str(args, "output")?;
    if !OutFormat::for_output(out, opt_str(args, "format"))?.supports_alpha() {
        return Err("output must support transparency (.png, .webp, .tif or .gif)".into());
    }
    let tol = num(args, "tolerance", 12.0, 1.0, 60.0)?;
    let (norm, _, img) = load::open(ctx, rel)?;
    let mut a = img.to_rgba8();
    let (w, h) = a.dimensions();
    let border: Vec<Rgb> = (0..w)
        .flat_map(|x| [(x, 0), (x, h - 1)])
        .chain((0..h).flat_map(|y| [(0, y), (w - 1, y)]))
        .map(|(x, y)| {
            let p = a.get_pixel(x, y);
            [p.0[0], p.0[1], p.0[2]]
        })
        .collect();
    let bgc = color::palette(&border, 1).first().map(|c| c.0).ok_or("empty image")?;
    let bl = color::to_lab(bgc);
    let mut lab_cache = vec![f32::NAN; (w * h) as usize];
    let mut close = |a: &RgbaImage, x: u32, y: u32| -> bool {
        let i = (y * w + x) as usize;
        if lab_cache[i].is_nan() {
            let p = a.get_pixel(x, y);
            lab_cache[i] = color::delta_e(color::to_lab([p.0[0], p.0[1], p.0[2]]), bl) as f32;
        }
        (lab_cache[i] as f64) <= tol
    };
    let mut seen = vec![false; (w * h) as usize];
    let mut stack: Vec<(u32, u32)> = Vec::new();
    for x in 0..w {
        stack.push((x, 0));
        stack.push((x, h - 1));
    }
    for y in 0..h {
        stack.push((0, y));
        stack.push((w - 1, y));
    }
    let mut removed = 0usize;
    while let Some((x, y)) = stack.pop() {
        let i = (y * w + x) as usize;
        if seen[i] {
            continue;
        }
        seen[i] = true;
        if !close(&a, x, y) {
            continue;
        }
        removed += 1;
        for (dx, dy) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1)] {
            let (nx, ny) = (x as i64 + dx, y as i64 + dy);
            if nx >= 0 && ny >= 0 && nx < w as i64 && ny < h as i64 && !seen[(ny as u32 * w + nx as u32) as usize] {
                stack.push((nx as u32, ny as u32));
            }
        }
    }
    for (i, p) in a.pixels_mut().enumerate() {
        if seen[i] && lab_cache[i] as f64 <= tol {
            p.0[3] = 0;
        }
    }
    let wr = save(ctx, args, "image_remove_background", &DynamicImage::ImageRgba8(a))?;
    Ok(done(
        &norm,
        wr,
        json!({
            "background": color::describe(bgc),
            "removed_percent": (removed as f64 / (w * h) as f64 * 1000.0).round() / 10.0,
            "method": "basic: flood fill from the edges over pixels close to the border colour (works for plain backgrounds only)",
        }),
    ))
}

pub fn image_trace(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let out = req_str(args, "output")?;
    crate::svg::check_svg_out(out)?;
    exec::require(Tool::Potrace, "bitmap tracing")?;
    let thresh = num(args, "threshold", 128.0, 0.0, 255.0)?;
    let invert = opt_bool(args, "invert", false);
    let turd = uint(args, "turdsize", 2, 0, 10_000)?;
    let alpha = num(args, "alphamax", 1.0, 0.0, 1.3334)?;
    let opt = num(args, "opttolerance", 0.2, 0.0, 5.0)?;
    let (norm, _, img) = load::open(ctx, rel)?;
    let g = img.to_luma_alpha8();
    let (w, h) = g.dimensions();
    // PBM (P4): 1 = black = traced.
    let mut pbm = format!("P4\n{w} {h}\n").into_bytes();
    let row = w.div_ceil(8) as usize;
    let mut black = 0usize;
    for y in 0..h {
        let mut bits = vec![0u8; row];
        for x in 0..w {
            let p = g.get_pixel(x, y).0;
            let lum = if p[1] < 128 { 255.0 } else { p[0] as f64 };
            let ink = (lum < thresh) != invert;
            if ink {
                bits[(x / 8) as usize] |= 0x80 >> (x % 8);
                black += 1;
            }
        }
        pbm.extend_from_slice(&bits);
    }
    let job = ctx.job_dir()?;
    std::fs::write(job.path().join("in.pbm"), &pbm).map_err(|e| e.to_string())?;
    let a: Vec<OsString> = vec![
        "-s".into(),
        "-t".into(),
        turd.to_string().into(),
        "-a".into(),
        format!("{alpha:.4}").into(),
        "-O".into(),
        format!("{opt:.4}").into(),
        "-o".into(),
        "./out.svg".into(),
        "./in.pbm".into(),
    ];
    let o = exec::run(ctx, Tool::Potrace, &a, job.path(), None)?;
    if !o.ok() {
        return Err(format!("potrace failed: {}", o.stderr_text()));
    }
    let svg = std::fs::read_to_string(job.path().join("out.svg")).map_err(|e| format!("potrace output: {e}"))?;
    let (doc, _) = crate::svg::sanitize_str(&svg)?;
    let text = doc.serialize();
    let paths = text.matches("<path").count();
    let wr = ctx.write_output("image_trace", out, text.as_bytes(), opt_bool(args, "overwrite", false))?;
    Ok(done(&norm, wr, json!({ "paths": paths, "ink_percent": (black as f64 / (w * h) as f64 * 1000.0).round() / 10.0, "threshold": thresh })))
}

pub fn video_frame(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    req_str(args, "output")?;
    exec::require(Tool::Ffmpeg, "grabbing a video frame")?;
    let t = num(args, "time_s", 0.0, 0.0, 86_400.0)?;
    let (norm, bytes) = ctx.read_input(rel)?;
    let kind = load::sniff(&bytes);
    let demux = match kind {
        Kind::Mp4 | Kind::Mov => "mov",
        Kind::Webm => "matroska",
        Kind::Avi => "avi",
        _ => return Err(format!("{norm} is not an mp4, mov, webm/mkv or avi video")),
    };
    let job = ctx.job_dir()?;
    let name = format!("in.{}", kind.ext());
    std::fs::write(job.path().join(&name), &bytes).map_err(|e| e.to_string())?;
    let a: Vec<OsString> = vec![
        "-nostdin".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-protocol_whitelist".into(),
        "file".into(),
        "-f".into(),
        demux.into(),
        "-ss".into(),
        format!("{t:.3}").into(),
        "-i".into(),
        format!("./{name}").into(),
        "-frames:v".into(),
        "1".into(),
        "-f".into(),
        "image2".into(),
        "-c:v".into(),
        "png".into(),
        "./out.png".into(),
    ];
    let o = exec::run(ctx, Tool::Ffmpeg, &a, job.path(), None)?;
    let png = std::fs::read(job.path().join("out.png")).map_err(|_| format!("ffmpeg produced no frame at {t} s: {}", o.stderr_text()))?;
    let img = load::decode(ctx, &png)?;
    let wr = save(ctx, args, "video_frame", &img)?;
    Ok(done(&norm, wr, json!({ "time_s": t })))
}

pub fn pdf_page_to_image(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    req_str(args, "output")?;
    exec::require(Tool::Pdftoppm, "rendering PDF pages")?;
    let page = uint(args, "page", 1, 1, 100_000)?;
    let dpi = uint(args, "dpi", 150, 36, 300)?;
    let (norm, bytes) = ctx.read_input(rel)?;
    if load::sniff(&bytes) != Kind::Pdf {
        return Err(format!("{norm} is not a PDF"));
    }
    let job = ctx.job_dir()?;
    std::fs::write(job.path().join("in.pdf"), &bytes).map_err(|e| e.to_string())?;
    let a: Vec<OsString> = vec![
        "-f".into(),
        page.to_string().into(),
        "-l".into(),
        page.to_string().into(),
        "-r".into(),
        dpi.to_string().into(),
        // Crop the rendered area at 8192 px per side (limits huge pages).
        "-W".into(),
        "8192".into(),
        "-H".into(),
        "8192".into(),
        "-png".into(),
        "-singlefile".into(),
        "./in.pdf".into(),
        "./out".into(),
    ];
    let o = exec::run(ctx, Tool::Pdftoppm, &a, job.path(), None)?;
    let png = std::fs::read(job.path().join("out.png")).map_err(|_| format!("pdftoppm rendered nothing (page {page}): {}", o.stderr_text()))?;
    let img = load::decode(ctx, &png)?;
    let wr = save(ctx, args, "pdf_page_to_image", &img)?;
    Ok(done(&norm, wr, json!({ "page": page, "dpi": dpi })))
}
