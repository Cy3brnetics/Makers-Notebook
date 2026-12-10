//! Read-only tools that give a model context about an image: info,
//! deterministic description, tiles/zoom/grid, compare, measure, colour
//! sampling (with a resistor reader), barcodes, EXIF and OCR.

use crate::color::{self, Rgb};
use crate::ctx::{self, add_untrusted, num, opt_bool, opt_str, req_str, uint, Ctx};
use crate::exec::{self, Tool};
use crate::exif;
use crate::load::{self, Kind};
use crate::svg::dom;
use image::{DynamicImage, GenericImageView, Rgba, RgbaImage};
use serde_json::{json, Value};
use std::ffi::OsString;

fn rgb(p: &Rgba<u8>) -> Rgb {
    [p.0[0], p.0[1], p.0[2]]
}

fn r1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}
fn r3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

// ---- image_info -------------------------------------------------------------

pub fn image_info(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let include_gps = opt_bool(args, "include_gps", false);
    let (norm, bytes) = ctx.read_input(rel)?;
    let kind = load::sniff(&bytes);
    let mut out = json!({ "path": norm, "format": kind.name(), "file_bytes": bytes.len() });
    let o = out.as_object_mut().expect("object");
    let meta = exif::read(&bytes, kind);
    if let Some(fmt) = kind.image_format() {
        let reader = image::ImageReader::with_format(std::io::Cursor::new(&bytes), fmt);
        let dec = reader.into_decoder().map_err(|e| format!("{norm}: cannot read header: {e}"))?;
        use image::ImageDecoder;
        let (w, h) = dec.dimensions();
        let ct = dec.color_type();
        o.insert("width".into(), json!(w));
        o.insert("height".into(), json!(h));
        o.insert("megapixels".into(), json!(r1(w as f64 * h as f64 / 1e6)));
        o.insert("color_type".into(), json!(format!("{ct:?}")));
        o.insert("channels".into(), json!(ct.channel_count()));
        o.insert("bits_per_channel".into(), json!(ct.bits_per_pixel() / ct.channel_count() as u16));
        o.insert("has_alpha".into(), json!(ct.has_alpha()));
        if kind == Kind::Gif {
            o.insert("frames".into(), json!(gif_frames(&bytes)));
        }
    } else if kind == Kind::Svg {
        let text = String::from_utf8_lossy(&bytes);
        let (doc, _) = crate::svg::sanitize::sanitize_str(&text)?;
        let s = crate::svg::inspect::size_info(&doc);
        o.insert("svg".into(), s);
    } else if kind.is_video() {
        o.insert("video".into(), probe_video(ctx, &bytes, kind).unwrap_or_else(|e| json!({ "note": e })));
    } else if kind.magick_coder().is_some() {
        o.insert("note".into(), json!("not decoded in-process; image_convert can turn it into PNG (needs ImageMagick)"));
    }
    if let Some((x, y)) = meta.dpi {
        o.insert("dpi".into(), json!([x, y]));
    }
    let mut ex = meta.exif.clone();
    if let Some(or) = meta.orientation {
        ex.insert("orientation".into(), json!(or));
        ex.insert("orientation_meaning".into(), json!(orientation_text(or)));
    }
    ex.insert("gps_present".into(), json!(meta.gps_present));
    if include_gps {
        if let Some((a, b)) = meta.gps {
            ex.insert("gps".into(), json!({ "lat": a, "lon": b }));
        }
    }
    o.insert("exif".into(), Value::Object(ex));
    if !meta.chunks.is_empty() {
        o.insert("metadata_blocks".into(), json!(meta.chunks));
    }
    let texts = meta.texts.iter().map(|(k, v)| json!({ "source": k, "text": v })).collect();
    add_untrusted(&mut out, texts);
    Ok(out)
}

fn orientation_text(o: u16) -> &'static str {
    match o {
        1 => "normal",
        2 => "mirrored horizontally",
        3 => "rotated 180",
        4 => "mirrored vertically",
        5 => "mirrored and rotated 90 counter-clockwise",
        6 => "rotated 90 clockwise to display",
        7 => "mirrored and rotated 90 clockwise",
        8 => "rotated 90 counter-clockwise to display",
        _ => "unknown",
    }
}

fn gif_frames(bytes: &[u8]) -> usize {
    use image::AnimationDecoder;
    let Ok(dec) = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes)) else { return 0 };
    dec.into_frames().take(10_000).take_while(|f| f.is_ok()).count()
}

fn probe_video(ctx: &Ctx, bytes: &[u8], kind: Kind) -> Result<Value, String> {
    exec::require(Tool::Ffprobe, "video info")?;
    let job = ctx.job_dir()?;
    let name = format!("in.{}", kind.ext());
    std::fs::write(job.path().join(&name), bytes).map_err(|e| e.to_string())?;
    let args = exec::os(&[
        "-v",
        "error",
        "-protocol_whitelist",
        "file",
        "-show_entries",
        "format=duration:stream=codec_type,codec_name,width,height,nb_frames,avg_frame_rate",
        "-of",
        "json",
        &format!("./{name}"),
    ]);
    let o = exec::run(ctx, Tool::Ffprobe, &args, job.path(), None)?;
    if !o.ok() {
        return Err(format!("ffprobe failed: {}", o.stderr_text()));
    }
    let v: Value = serde_json::from_slice(&o.stdout).map_err(|e| e.to_string())?;
    Ok(v)
}

// ---- image statistics ---------------------------------------------------------

/// Luma 0..255 for an RGBA buffer.
pub fn gray(img: &RgbaImage) -> Vec<f32> {
    img.pixels().map(|p| 0.299 * p.0[0] as f32 + 0.587 * p.0[1] as f32 + 0.114 * p.0[2] as f32).collect()
}

/// Variance of the 4-neighbour Laplacian (higher = sharper).
pub fn laplacian_variance(g: &[f32], w: usize, h: usize) -> f64 {
    if w < 3 || h < 3 {
        return 0.0;
    }
    let mut sum = 0.0f64;
    let mut sq = 0.0f64;
    let mut n = 0.0f64;
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let i = y * w + x;
            let l = (g[i - 1] + g[i + 1] + g[i - w] + g[i + w] - 4.0 * g[i]) as f64;
            sum += l;
            sq += l * l;
            n += 1.0;
        }
    }
    let m = sum / n;
    sq / n - m * m
}

struct Edges {
    density: f64,
    axis_frac: f64,
    mag: Vec<f32>,
}

fn sobel(g: &[f32], w: usize, h: usize, thresh: f32) -> Edges {
    let mut mag = vec![0.0f32; w * h];
    let (mut strong, mut axis) = (0usize, 0usize);
    if w >= 3 && h >= 3 {
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let p = |dx: isize, dy: isize| g[((y as isize + dy) as usize) * w + (x as isize + dx) as usize];
                let gx = p(1, -1) + 2.0 * p(1, 0) + p(1, 1) - p(-1, -1) - 2.0 * p(-1, 0) - p(-1, 1);
                let gy = p(-1, 1) + 2.0 * p(0, 1) + p(1, 1) - p(-1, -1) - 2.0 * p(0, -1) - p(1, -1);
                let m = (gx * gx + gy * gy).sqrt() / 4.0;
                mag[y * w + x] = m;
                if m > thresh {
                    strong += 1;
                    let a = gy.atan2(gx).to_degrees().rem_euclid(90.0);
                    if !(10.0..=80.0).contains(&a) {
                        axis += 1;
                    }
                }
            }
        }
    }
    let total = (w * h).max(1) as f64;
    Edges { density: strong as f64 / total, axis_frac: if strong > 0 { axis as f64 / strong as f64 } else { 0.0 }, mag }
}

fn brightness_label(l: f64) -> &'static str {
    match l {
        l if l < 20.0 => "very dark",
        l if l < 40.0 => "dark",
        l if l < 65.0 => "medium brightness",
        l if l < 85.0 => "bright",
        _ => "very bright",
    }
}

fn contrast_label(sd: f64) -> &'static str {
    match sd {
        s if s < 8.0 => "very low contrast",
        s if s < 16.0 => "low contrast",
        s if s < 28.0 => "normal contrast",
        _ => "high contrast",
    }
}

fn sharpness_label(v: f64) -> &'static str {
    match v {
        v if v < 15.0 => "very blurry",
        v if v < 60.0 => "blurry",
        v if v < 200.0 => "slightly soft",
        _ => "sharp",
    }
}

const NINE: [&str; 9] = ["top-left", "top", "top-right", "left", "center", "right", "bottom-left", "bottom", "bottom-right"];

/// Name of the 3x3 region containing a point.
pub fn region_name(x: f64, y: f64, w: f64, h: f64) -> &'static str {
    let c = ((x / w * 3.0).floor() as usize).min(2);
    let r = ((y / h * 3.0).floor() as usize).min(2);
    NINE[r * 3 + c]
}

// ---- image_describe -------------------------------------------------------------

pub fn image_describe(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let k = uint(args, "colors", 5, 1, 10)? as usize;
    let (norm, bytes, img) = load::open(ctx, rel)?;
    let (w0, h0) = img.dimensions();
    let a = load::analysis_copy(&img, 512);
    let (w, h) = (a.width() as usize, a.height() as usize);
    let px: Vec<Rgb> = a.pixels().filter(|p| p.0[3] > 16).map(rgb).collect();
    let transparent_frac = 1.0 - px.len() as f64 / (w * h) as f64;
    let pal = color::palette(&px, k);
    let labs: Vec<[f64; 3]> = px.iter().step_by((px.len() / 50_000).max(1)).map(|c| color::to_lab(*c)).collect();
    let n = labs.len().max(1) as f64;
    let mean_l = labs.iter().map(|l| l[0]).sum::<f64>() / n;
    let sd_l = (labs.iter().map(|l| (l[0] - mean_l).powi(2)).sum::<f64>() / n).sqrt();
    let g = gray(&a);
    let sharp = laplacian_variance(&g, w, h);
    let edges = sobel(&g, w, h, 24.0);

    // 3x3 layout.
    let mut layout = Vec::new();
    for r in 0..3 {
        for c in 0..3 {
            let (x0, x1) = (c * w / 3, ((c + 1) * w / 3).max(c * w / 3 + 1));
            let (y0, y1) = (r * h / 3, ((r + 1) * h / 3).max(r * h / 3 + 1));
            let mut s = [0f64; 3];
            let mut cnt = 0f64;
            let mut e = 0usize;
            for y in y0..y1.min(h) {
                for x in x0..x1.min(w) {
                    let p = a.get_pixel(x as u32, y as u32);
                    for i in 0..3 {
                        s[i] += p.0[i] as f64;
                    }
                    cnt += 1.0;
                    if edges.mag[y * w + x] > 24.0 {
                        e += 1;
                    }
                }
            }
            let mean = [(s[0] / cnt) as u8, (s[1] / cnt) as u8, (s[2] / cnt) as u8];
            let dens = e as f64 / cnt.max(1.0);
            let busy = match dens {
                d if d < 0.01 => "empty",
                d if d < 0.06 => "some detail",
                _ => "busy",
            };
            layout.push(json!({ "region": NINE[r * 3 + c], "mean": color::describe(mean), "edge_density": r3(dens), "content": busy }));
        }
    }

    let kind = classify(&a, &px, &edges);
    let main_colours: Vec<String> =
        pal.iter().take(3).map(|(c, s)| format!("{} ({:.0}%)", color::name(*c), s * 100.0)).collect();
    let busy: Vec<&str> =
        layout.iter().filter(|l| l["content"] == "busy").filter_map(|l| l["region"].as_str()).collect();
    let mut summary = format!(
        "A {w0}x{h0} {}, {}, {} image; probably {} (guess, confidence {:.2}). Main colours: {}.",
        if w0 > h0 * 11 / 10 {
            "landscape"
        } else if h0 > w0 * 11 / 10 {
            "portrait"
        } else {
            "square-ish"
        },
        brightness_label(mean_l),
        sharpness_label(sharp),
        kind[0].0,
        kind[0].1,
        main_colours.join(", ")
    );
    if busy.is_empty() {
        summary.push_str(" No region is busy.");
    } else {
        summary.push_str(&format!(" Most detail: {}.", busy.join(", ")));
    }
    let mut untrusted = Vec::new();
    let codes = if exec::find(Tool::Zbarimg).is_some() {
        match zbar(ctx, &img, false) {
            Ok(list) => {
                let mut out = Vec::new();
                for (i, (ty, data, poly)) in list.into_iter().enumerate() {
                    untrusted.push(json!({ "source": format!("barcode[{i}] {ty}"), "text": data }));
                    out.push(json!({ "index": i, "type": ty, "polygon": poly }));
                }
                json!(out)
            }
            Err(e) => json!({ "note": e }),
        }
    } else {
        json!({ "note": "barcode reading needs zbarimg (zbar)" })
    };
    let text = if exec::find(Tool::Tesseract).is_some() {
        match ocr(ctx, &img) {
            Ok((t, regions)) => {
                if !t.trim().is_empty() {
                    untrusted.push(json!({ "source": "ocr", "text": t }));
                }
                json!({ "regions": regions })
            }
            Err(e) => json!({ "note": e }),
        }
    } else {
        json!({ "note": "OCR not available (install tesseract)" })
    };
    let meta = exif::read(&bytes, load::sniff(&bytes));
    let mut out = json!({
        "path": norm,
        "width": w0,
        "height": h0,
        "summary": summary,
        "palette": pal.iter().map(|(c, s)| json!({ "hex": color::hex(*c), "name": color::name(*c), "share": r3(*s) })).collect::<Vec<_>>(),
        "brightness": { "score": r1(mean_l), "label": brightness_label(mean_l) },
        "contrast": { "score": r1(sd_l), "label": contrast_label(sd_l) },
        "sharpness": { "score": r1(sharp), "label": sharpness_label(sharp), "method": "Laplacian variance at 512 px" },
        "edge_density": r3(edges.density),
        "straight_edge_ratio": r3(edges.axis_frac),
        "transparent_fraction": r3(transparent_frac),
        "layout_3x3": layout,
        "kind_guess": kind.iter().take(3).map(|(k, s)| json!({ "kind": k, "confidence": r3(*s) })).collect::<Vec<_>>(),
        "kind_note": "heuristic guess from colour count, flat areas, edge directions and saturation",
        "codes": codes,
        "text": text,
        "exif_orientation": meta.orientation,
    });
    add_untrusted(&mut out, untrusted);
    Ok(out)
}

/// Heuristic image kind, best first, with normalised confidences.
fn classify(a: &RgbaImage, px: &[Rgb], edges: &Edges) -> Vec<(&'static str, f64)> {
    use std::collections::HashMap;
    let (w, h) = (a.width() as usize, a.height() as usize);
    let total = px.len().max(1) as f64;
    let mut counts: HashMap<[u8; 3], usize> = HashMap::new();
    let (mut sat, mut green, mut white, mut dark, mut copper) = (0f64, 0f64, 0f64, 0f64, 0f64);
    for c in px {
        *counts.entry(*c).or_default() += 1;
        let (hue, s, v) = color::hsv(*c);
        sat += s;
        if (75.0..170.0).contains(&hue) && s > 0.35 && v > 0.15 {
            green += 1.0;
        }
        if v > 0.88 && s < 0.12 {
            white += 1.0;
        }
        if v < 0.15 {
            dark += 1.0;
        }
        if (20.0..50.0).contains(&hue) && s > 0.4 && v > 0.45 {
            copper += 1.0;
        }
    }
    let (sat, green, white, _dark, copper) = (sat / total, green / total, white / total, dark / total, copper / total);
    let mut freq: Vec<usize> = counts.values().copied().collect();
    freq.sort_unstable_by(|a, b| b.cmp(a));
    let top8 = freq.iter().take(8).sum::<usize>() as f64 / total;
    let richness = ((counts.len() as f64).ln() / (total.ln().max(1.0))).clamp(0.0, 1.0);
    // Exactly flat pixels (identical to right and lower neighbour).
    let mut flat = 0usize;
    for y in 0..h.saturating_sub(1) {
        for x in 0..w.saturating_sub(1) {
            let p = a.get_pixel(x as u32, y as u32);
            if p == a.get_pixel(x as u32 + 1, y as u32) && p == a.get_pixel(x as u32, y as u32 + 1) {
                flat += 1;
            }
        }
    }
    let flat = flat as f64 / (w * h).max(1) as f64;
    // Border uniformity (renders and product shots often sit on a plain background).
    let mut border = Vec::new();
    for x in 0..w {
        border.push(color::to_lab(rgb(a.get_pixel(x as u32, 0))));
        border.push(color::to_lab(rgb(a.get_pixel(x as u32, h as u32 - 1))));
    }
    let bm = border.iter().fold([0.0; 3], |s, l| [s[0] + l[0], s[1] + l[1], s[2] + l[2]]);
    let bn = border.len().max(1) as f64;
    let bm = [bm[0] / bn, bm[1] / bn, bm[2] / bn];
    let bvar = border.iter().map(|l| color::delta_e(*l, bm)).sum::<f64>() / bn;
    let border_uniform = (1.0 - bvar / 20.0).clamp(0.0, 1.0);
    let axis = edges.axis_frac;
    let mut s = [
        ("screenshot", 0.35 * flat + 0.3 * axis + 0.25 * top8 + 0.1 * (1.0 - white).min(1.0)),
        ("diagram", 0.3 * white + 0.25 * top8 + 0.2 * axis + 0.15 * flat + 0.1 * sat.min(0.5) * 2.0),
        ("schematic", 0.3 * white + 0.25 * axis + 0.25 * (1.0 - sat * 2.0).max(0.0) + 0.2 * top8 - 0.2 * edges.density.min(0.5)),
        ("pcb", (green * 2.2).min(1.0) * 0.6 + 0.15 * axis + 0.15 * (copper * 8.0).min(1.0) + 0.1 * (1.0 - flat)),
        ("photo", 0.35 * (1.0 - flat) + 0.3 * (1.0 - top8) + 0.25 * richness + 0.1 * (1.0 - axis)),
        ("3d render", 0.3 * (1.0 - top8) + 0.3 * border_uniform + 0.2 * (1.0 - edges.density * 5.0).max(0.0) + 0.2 * (1.0 - flat) - 0.1 * richness),
    ];
    for v in s.iter_mut() {
        v.1 = v.1.max(0.0);
    }
    s.sort_by(|a, b| b.1.total_cmp(&a.1));
    // Softmax-ish sharpening, then normalise.
    let e: Vec<f64> = s.iter().map(|(_, v)| (v * 6.0).exp()).collect();
    let sum: f64 = e.iter().sum();
    s.iter().zip(e).map(|((k, _), x)| (*k, x / sum)).collect()
}

// ---- tiles / zoom / grid ------------------------------------------------------------

fn col_letter(c: u32) -> char {
    (b'A' + c as u8) as char
}

/// `C2` -> (col 2, row 1).
pub fn parse_cell(cell: &str, rows: u32, cols: u32) -> Result<(u32, u32), String> {
    let cell = cell.trim().to_ascii_uppercase();
    let mut ch = cell.chars();
    let l = ch.next().ok_or("empty cell")?;
    let num: String = ch.collect();
    if !l.is_ascii_uppercase() {
        return Err(format!("cell {cell:?} must look like A1"));
    }
    let c = l as u32 - 'A' as u32;
    let r: u32 = num.parse().map_err(|_| format!("cell {cell:?} must look like A1"))?;
    if c >= cols || r == 0 || r > rows {
        return Err(format!("cell {cell} is outside a {cols}x{rows} grid (A1..{}{rows})", col_letter(cols - 1)));
    }
    Ok((c, r - 1))
}

/// Pixel box of a grid cell.
pub fn cell_box(w: u32, h: u32, rows: u32, cols: u32, c: u32, r: u32) -> (u32, u32, u32, u32) {
    let x0 = c * w / cols;
    let x1 = (c + 1) * w / cols;
    let y0 = r * h / rows;
    let y1 = (r + 1) * h / rows;
    (x0, y0, (x1 - x0).max(1), (y1 - y0).max(1))
}

fn grid_args(args: &Value, d: u32) -> Result<(u32, u32), String> {
    Ok((uint(args, "rows", d, 1, 12)?, uint(args, "cols", d, 1, 12)?))
}

pub fn image_tiles(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let (rows, cols) = grid_args(args, 3)?;
    let mut tile_px = uint(args, "tile_px", 384, 32, 1024)?;
    let overlap = num(args, "overlap_pct", 0.0, 0.0, 25.0)? / 100.0;
    let mode = ctx::choice(args, "mode", "base64", &["base64", "temp"])?;
    let max_bytes = uint(args, "max_bytes", ctx.limits.max_inline_bytes as u32, 4096, ctx.limits.max_inline_bytes as u32)? as usize;
    let (norm, _, img) = load::open(ctx, rel)?;
    let (w, h) = img.dimensions();
    let boxes: Vec<(String, (u32, u32, u32, u32))> = (0..rows)
        .flat_map(|r| (0..cols).map(move |c| (r, c)))
        .map(|(r, c)| {
            let (x, y, bw, bh) = cell_box(w, h, rows, cols, c, r);
            let ox = (bw as f64 * overlap) as u32;
            let oy = (bh as f64 * overlap) as u32;
            let x0 = x.saturating_sub(ox);
            let y0 = y.saturating_sub(oy);
            let x1 = (x + bw + ox).min(w);
            let y1 = (y + bh + oy).min(h);
            (format!("{}{}", col_letter(c), r + 1), (x0, y0, x1 - x0, y1 - y0))
        })
        .collect();
    let tiles_dir = if mode == "temp" {
        let d = ctx.work_dir.join("tiles").join(format!(
            "{}-{}",
            norm.replace(['/', '.'], "_"),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
        ));
        std::fs::create_dir_all(&d).map_err(|e| format!("tiles dir: {e}"))?;
        Some(d)
    } else {
        None
    };
    loop {
        let mut tiles = Vec::new();
        let mut total = 0usize;
        for (label, (x, y, bw, bh)) in &boxes {
            let t = load::fit_within(&img.crop_imm(*x, *y, *bw, *bh), tile_px);
            let png = load::png_bytes(&t)?;
            let mut e = json!({ "cell": label, "x": x, "y": y, "width": bw, "height": bh, "tile_width": t.width(), "tile_height": t.height() });
            if let Some(d) = &tiles_dir {
                let p = d.join(format!("{label}.png"));
                std::fs::write(&p, &png).map_err(|e| e.to_string())?;
                e["file"] = json!(p.to_string_lossy());
            } else {
                total += png.len() * 4 / 3 + 4;
                e["png_base64"] = json!(load::b64(&png));
            }
            tiles.push(e);
        }
        if tiles_dir.is_some() || total <= max_bytes {
            return Ok(json!({
                "path": norm,
                "width": w,
                "height": h,
                "rows": rows,
                "cols": cols,
                "naming": "letter = column from the left (A..), number = row from the top (1..)",
                "tiles": tiles,
            }));
        }
        if tile_px <= 48 {
            return Err("tiles do not fit the size limit; use fewer rows/cols or mode \"temp\"".into());
        }
        tile_px = tile_px * 3 / 4;
    }
}

/// Region from `cell` (+rows/cols), `box` {x,y,w,h} px, or `box_pct` {x,y,w,h} percent.
pub fn region(args: &Value, w: u32, h: u32) -> Result<Option<(u32, u32, u32, u32)>, String> {
    if let Some(cell) = opt_str(args, "cell") {
        let (rows, cols) = grid_args(args, 3)?;
        let (c, r) = parse_cell(cell, rows, cols)?;
        return Ok(Some(cell_box(w, h, rows, cols, c, r)));
    }
    let pct = args.get("box_pct").is_some();
    let Some(b) = args.get("box").or_else(|| args.get("box_pct")) else { return Ok(None) };
    let g = |k: &str| -> Result<f64, String> {
        let v = b.get(k).and_then(Value::as_f64).ok_or_else(|| format!("box needs numeric {k}"))?;
        if !v.is_finite() || v < 0.0 {
            return Err(format!("box {k} must be >= 0"));
        }
        Ok(v)
    };
    let (mut x, mut y, mut bw, mut bh) = (g("x")?, g("y")?, g("w")?, g("h")?);
    if pct {
        x = x / 100.0 * w as f64;
        bw = bw / 100.0 * w as f64;
        y = y / 100.0 * h as f64;
        bh = bh / 100.0 * h as f64;
    }
    let x0 = (x.floor() as u32).min(w.saturating_sub(1));
    let y0 = (y.floor() as u32).min(h.saturating_sub(1));
    let x1 = ((x + bw).ceil() as u32).min(w);
    let y1 = ((y + bh).ceil() as u32).min(h);
    if x1 <= x0 || y1 <= y0 {
        return Err("box is empty or outside the image".into());
    }
    Ok(Some((x0, y0, x1 - x0, y1 - y0)))
}

pub fn image_zoom(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let size = uint(args, "size", 512, 32, 2048)?;
    let pixelated = opt_bool(args, "pixelated", false);
    let (norm, _, img) = load::open(ctx, rel)?;
    let (w, h) = img.dimensions();
    let (x, y, bw, bh) = region(args, w, h)?.ok_or("give \"cell\", \"box\" {x,y,w,h} or \"box_pct\"")?;
    let crop = img.crop_imm(x, y, bw, bh);
    let filter = if pixelated { image::imageops::FilterType::Nearest } else { image::imageops::FilterType::Lanczos3 };
    let scale = size as f64 / bw.max(bh) as f64;
    let nw = ((bw as f64 * scale).round() as u32).max(1);
    let nh = ((bh as f64 * scale).round() as u32).max(1);
    let z = crop.resize_exact(nw, nh, filter);
    let (b64, ow, oh) = load::preview_b64(&z, size, ctx.limits.max_inline_bytes)?;
    Ok(json!({ "path": norm, "box": { "x": x, "y": y, "w": bw, "h": bh }, "scale": r3(scale), "width": ow, "height": oh, "png_base64": b64 }))
}

pub fn grid_overlay(img: &DynamicImage, rows: u32, cols: u32) -> (RgbaImage, Vec<Value>) {
    let mut c = img.to_rgba8();
    let (w, h) = c.dimensions();
    let lw = (w.max(h) as f64 / 400.0).clamp(1.0, 6.0);
    let scale = ((w.min(h) / cols.max(rows)) / 60).clamp(1, 6);
    let yellow = Rgba([255, 225, 0, 255]);
    let black = Rgba([0, 0, 0, 255]);
    let mut cells = Vec::new();
    for i in 1..cols {
        let x = (i * w / cols) as f64;
        crate::draw::line(&mut c, (x, 0.0), (x, h as f64), lw + 2.0, black);
        crate::draw::line(&mut c, (x, 0.0), (x, h as f64), lw, yellow);
    }
    for i in 1..rows {
        let y = (i * h / rows) as f64;
        crate::draw::line(&mut c, (0.0, y), (w as f64, y), lw + 2.0, black);
        crate::draw::line(&mut c, (0.0, y), (w as f64, y), lw, yellow);
    }
    for r in 0..rows {
        for col in 0..cols {
            let (x, y, bw, bh) = cell_box(w, h, rows, cols, col, r);
            let name = format!("{}{}", col_letter(col), r + 1);
            crate::draw::label(&mut c, x as i64 + 2, y as i64 + 2, &name, scale, black, yellow);
            cells.push(json!({ "cell": name, "x": x, "y": y, "w": bw, "h": bh }));
        }
    }
    (c, cells)
}

pub fn image_grid_overlay(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let (rows, cols) = grid_args(args, 4)?;
    let max_side = uint(args, "max_side", 1600, 128, 4096)?;
    let (norm, _, img) = load::open(ctx, rel)?;
    let base = load::fit_within(&img, max_side);
    let sx = img.width() as f64 / base.width() as f64;
    let (over, cells) = grid_overlay(&base, rows, cols);
    let cells: Vec<Value> = cells
        .into_iter()
        .map(|mut c| {
            for k in ["x", "y", "w", "h"] {
                c[k] = json!((c[k].as_f64().unwrap_or(0.0) * sx).round());
            }
            c
        })
        .collect();
    let (b64, ow, oh) = load::preview_b64(&DynamicImage::ImageRgba8(over), max_side, ctx.limits.max_inline_bytes)?;
    Ok(json!({
        "path": norm,
        "rows": rows, "cols": cols,
        "naming": "letter = column from the left, number = row from the top; boxes are in original image pixels",
        "cells": cells,
        "width": ow, "height": oh,
        "png_base64": b64,
    }))
}

// ---- image_compare ------------------------------------------------------------------

pub fn image_compare(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let ra = req_str(args, "a")?;
    let rb = req_str(args, "b")?;
    let thresh = num(args, "threshold", 24.0, 0.0, 255.0)? as i32;
    let want_diff = opt_bool(args, "diff_image", false);
    let (na, _, ia) = load::open(ctx, ra)?;
    let (nb, _, ib) = load::open(ctx, rb)?;
    let (wa, ha) = ia.dimensions();
    let (wb, hb) = ib.dimensions();
    let resized = (wa, ha) != (wb, hb);
    let a = load::analysis_copy(&ia, 2048);
    let (w, h) = a.dimensions();
    let b = ib.resize_exact(w, h, image::imageops::FilterType::Triangle).to_rgba8();
    let scale = wa as f64 / w as f64;
    let mut mask = vec![false; (w * h) as usize];
    let mut changed = 0usize;
    for (i, (pa, pb)) in a.pixels().zip(b.pixels()).enumerate() {
        let d = (0..4).map(|k| (pa.0[k] as i32 - pb.0[k] as i32).abs()).max().unwrap_or(0);
        if d > thresh {
            mask[i] = true;
            changed += 1;
        }
    }
    let ssim = ssim(&gray(&a), &gray(&b), w as usize, h as usize);
    let regions = changed_regions(&mask, w, h, scale, wa as f64, ha as f64);
    let pct = changed as f64 / (w * h) as f64 * 100.0;
    let mut out = json!({
        "a": na, "b": nb,
        "size_a": [wa, ha], "size_b": [wb, hb],
        "same_size": !resized,
        "note": if resized { "sizes differ; b was resized to a for the pixel comparison" } else { "" },
        "changed_percent": (pct * 1000.0).round() / 1000.0,
        "ssim": r3(ssim),
        "verdict": match (pct, ssim) {
            (0.0, _) => "identical (within threshold)",
            (p, s) if p < 0.5 && s > 0.98 => "nearly identical",
            (p, _) if p < 10.0 => "small local changes",
            _ => "substantially different",
        },
        "changed_regions": regions,
    });
    if want_diff {
        let mut d = RgbaImage::new(w, h);
        for (i, (x, y, p)) in a.enumerate_pixels().enumerate() {
            let g = (0.299 * p.0[0] as f32 + 0.587 * p.0[1] as f32 + 0.114 * p.0[2] as f32) as u8 / 3 + 120;
            d.put_pixel(x, y, if mask[i] { Rgba([255, 0, 0, 255]) } else { Rgba([g, g, g, 255]) });
        }
        let (b64, ow, oh) = load::preview_b64(&DynamicImage::ImageRgba8(d), 1024, ctx.limits.max_inline_bytes)?;
        out["diff_image"] = json!({ "png_base64": b64, "width": ow, "height": oh, "legend": "red = changed, grey = unchanged" });
    }
    Ok(out)
}

/// Mean SSIM over 8x8 windows (luma).
pub fn ssim(a: &[f32], b: &[f32], w: usize, h: usize) -> f64 {
    let c1 = (0.01f64 * 255.0).powi(2);
    let c2 = (0.03f64 * 255.0).powi(2);
    let mut total = 0.0;
    let mut n = 0.0;
    let win = 8;
    let mut y = 0;
    while y + win <= h.max(win) && y < h {
        let mut x = 0;
        while x < w {
            let (mut sa, mut sb, mut saa, mut sbb, mut sab, mut cnt) = (0f64, 0f64, 0f64, 0f64, 0f64, 0f64);
            for yy in y..(y + win).min(h) {
                for xx in x..(x + win).min(w) {
                    let pa = a[yy * w + xx] as f64;
                    let pb = b[yy * w + xx] as f64;
                    sa += pa;
                    sb += pb;
                    saa += pa * pa;
                    sbb += pb * pb;
                    sab += pa * pb;
                    cnt += 1.0;
                }
            }
            let (ma, mb) = (sa / cnt, sb / cnt);
            let va = saa / cnt - ma * ma;
            let vb = sbb / cnt - mb * mb;
            let cov = sab / cnt - ma * mb;
            total += ((2.0 * ma * mb + c1) * (2.0 * cov + c2)) / ((ma * ma + mb * mb + c1) * (va + vb + c2));
            n += 1.0;
            x += win;
        }
        y += win;
    }
    if n == 0.0 {
        1.0
    } else {
        total / n
    }
}

/// Tight bounds (x0, y0, x1, y1) and changed-pixel count of one block.
type Block = (u32, u32, u32, u32, usize);

fn changed_regions(mask: &[bool], w: u32, h: u32, scale: f64, fw: f64, fh: f64) -> Vec<Value> {
    let bs = (w.max(h) / 128).max(4);
    let bw = w.div_ceil(bs);
    let bh = h.div_ceil(bs);
    // Per block: tight bounds of changed pixels.
    let mut blocks: Vec<Option<Block>> = vec![None; (bw * bh) as usize];
    for y in 0..h {
        for x in 0..w {
            if mask[(y * w + x) as usize] {
                let bi = ((y / bs) * bw + x / bs) as usize;
                let e = blocks[bi].get_or_insert((x, y, x, y, 0));
                e.0 = e.0.min(x);
                e.1 = e.1.min(y);
                e.2 = e.2.max(x);
                e.3 = e.3.max(y);
                e.4 += 1;
            }
        }
    }
    let mut seen = vec![false; blocks.len()];
    let mut out: Vec<(u32, u32, u32, u32, usize)> = Vec::new();
    for start in 0..blocks.len() {
        if seen[start] || blocks[start].is_none() {
            continue;
        }
        let mut stack = vec![start];
        seen[start] = true;
        let mut acc = (u32::MAX, u32::MAX, 0u32, 0u32, 0usize);
        while let Some(i) = stack.pop() {
            let b = blocks[i].expect("set");
            acc = (acc.0.min(b.0), acc.1.min(b.1), acc.2.max(b.2), acc.3.max(b.3), acc.4 + b.4);
            let (bx, by) = ((i as u32) % bw, (i as u32) / bw);
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let (nx, ny) = (bx as i32 + dx, by as i32 + dy);
                    if nx < 0 || ny < 0 || nx >= bw as i32 || ny >= bh as i32 {
                        continue;
                    }
                    let j = (ny as u32 * bw + nx as u32) as usize;
                    if !seen[j] && blocks[j].is_some() {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        out.push(acc);
    }
    out.sort_by_key(|a| std::cmp::Reverse((a.2 - a.0 + 1) * (a.3 - a.1 + 1)));
    out.into_iter()
        .take(20)
        .map(|(x0, y0, x1, y1, n)| {
            let (x, y) = ((x0 as f64 * scale).floor(), (y0 as f64 * scale).floor());
            let (bw, bh) = (((x1 + 1) as f64 * scale).ceil() - x, ((y1 + 1) as f64 * scale).ceil() - y);
            json!({ "x": x, "y": y, "w": bw, "h": bh, "changed_pixels": n, "where": region_name(x + bw / 2.0, y + bh / 2.0, fw, fh) })
        })
        .collect()
}

// ---- image_measure --------------------------------------------------------------------

/// mm per pixel from `reference`: {p1, p2, mm} | {px_per_mm} | {dpi}.
fn mm_per_px(args: &Value) -> Result<Option<f64>, String> {
    let Some(r) = args.get("reference") else { return Ok(None) };
    if let Some(v) = r.get("px_per_mm").and_then(Value::as_f64) {
        return if v > 0.0 && v.is_finite() { Ok(Some(1.0 / v)) } else { Err("px_per_mm must be > 0".into()) };
    }
    if let Some(v) = r.get("dpi").and_then(Value::as_f64) {
        return if v > 0.0 && v.is_finite() { Ok(Some(25.4 / v)) } else { Err("dpi must be > 0".into()) };
    }
    let p1 = r.get("p1").and_then(ctx::point).ok_or("reference needs p1, p2 and mm (or px_per_mm, or dpi)")?;
    let p2 = r.get("p2").and_then(ctx::point).ok_or("reference needs p2")?;
    let mm = r.get("mm").and_then(Value::as_f64).filter(|v| *v > 0.0 && v.is_finite()).ok_or("reference.mm must be > 0")?;
    let d = ((p2.0 - p1.0).powi(2) + (p2.1 - p1.1).powi(2)).sqrt();
    if d < 1.0 {
        return Err("reference points are less than 1 px apart".into());
    }
    Ok(Some(mm / d))
}

pub fn image_measure(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let scale = mm_per_px(args)?;
    let mut out = json!({ "mm_per_px": scale.map(|s| (s * 1e6).round() / 1e6) });
    if let (Some(p1), Some(p2)) = (args.get("p1").and_then(ctx::point), args.get("p2").and_then(ctx::point)) {
        let (dx, dy) = (p2.0 - p1.0, p2.1 - p1.1);
        let d = (dx * dx + dy * dy).sqrt();
        out["distance"] = json!({
            "px": r3(d),
            "dx_px": r3(dx), "dy_px": r3(dy),
            "angle_deg": r3(dy.atan2(dx).to_degrees()),
            "angle_note": "from the +x axis, clockwise (image y points down)",
            "mm": scale.map(|s| r3(d * s)),
        });
    }
    if let Some(blob) = args.get("blob") {
        let rel = req_str(args, "path")?;
        let (_, _, img) = load::open(ctx, rel)?;
        let a = img.to_rgba8();
        let tol = blob.get("tolerance").and_then(Value::as_f64).unwrap_or(12.0).clamp(0.5, 100.0);
        let res = if let Some(seed) = blob.get("seed").and_then(ctx::point) {
            flood(&a, seed, tol)?
        } else if let Some(c) = blob.get("color").and_then(Value::as_str).and_then(color::parse_hex) {
            global_match(&a, c, tol)
        } else {
            return Err("blob needs \"seed\": [x, y] or \"color\": \"#rrggbb\"".into());
        };
        let (area, bbox, cx, cy) = res;
        let s2 = scale.map(|s| r3(area as f64 * s * s));
        out["blob"] = json!({
            "area_px": area,
            "area_mm2": s2,
            "bbox": { "x": bbox.0, "y": bbox.1, "w": bbox.2 - bbox.0 + 1, "h": bbox.3 - bbox.1 + 1 },
            "bbox_mm": scale.map(|s| json!({ "w": r3((bbox.2 - bbox.0 + 1) as f64 * s), "h": r3((bbox.3 - bbox.1 + 1) as f64 * s) })),
            "centroid": [r1(cx), r1(cy)],
            "equivalent_diameter_px": r3((4.0 * area as f64 / std::f64::consts::PI).sqrt()),
            "tolerance_delta_e": tol,
        });
    }
    if out.as_object().is_some_and(|o| o.len() == 1) {
        return Err("give p1 and p2 (distance), and/or path + blob (area); add reference for mm".into());
    }
    Ok(out)
}

type BlobStats = (usize, (u32, u32, u32, u32), f64, f64);

fn flood(a: &RgbaImage, seed: (f64, f64), tol: f64) -> Result<BlobStats, String> {
    let (w, h) = a.dimensions();
    let (sx, sy) = (seed.0.round() as i64, seed.1.round() as i64);
    if sx < 0 || sy < 0 || sx >= w as i64 || sy >= h as i64 {
        return Err("seed is outside the image".into());
    }
    let target = color::to_lab(rgb(a.get_pixel(sx as u32, sy as u32)));
    let mut seen = vec![false; (w * h) as usize];
    let mut stack = vec![(sx as u32, sy as u32)];
    seen[(sy as u32 * w + sx as u32) as usize] = true;
    let mut stats = (0usize, (u32::MAX, u32::MAX, 0, 0), 0.0, 0.0);
    while let Some((x, y)) = stack.pop() {
        stats.0 += 1;
        stats.1 = (stats.1 .0.min(x), stats.1 .1.min(y), stats.1 .2.max(x), stats.1 .3.max(y));
        stats.2 += x as f64;
        stats.3 += y as f64;
        for (dx, dy) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1)] {
            let (nx, ny) = (x as i64 + dx, y as i64 + dy);
            if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                continue;
            }
            let i = (ny as u32 * w + nx as u32) as usize;
            if !seen[i] && color::delta_e(color::to_lab(rgb(a.get_pixel(nx as u32, ny as u32))), target) <= tol {
                seen[i] = true;
                stack.push((nx as u32, ny as u32));
            }
        }
    }
    let n = stats.0 as f64;
    Ok((stats.0, stats.1, stats.2 / n, stats.3 / n))
}

fn global_match(a: &RgbaImage, c: Rgb, tol: f64) -> BlobStats {
    let target = color::to_lab(c);
    let mut stats = (0usize, (u32::MAX, u32::MAX, 0, 0), 0.0, 0.0);
    for (x, y, p) in a.enumerate_pixels() {
        if color::delta_e(color::to_lab(rgb(p)), target) <= tol {
            stats.0 += 1;
            stats.1 = (stats.1 .0.min(x), stats.1 .1.min(y), stats.1 .2.max(x), stats.1 .3.max(y));
            stats.2 += x as f64;
            stats.3 += y as f64;
        }
    }
    let n = (stats.0 as f64).max(1.0);
    if stats.0 == 0 {
        stats.1 = (0, 0, 0, 0);
    }
    (stats.0, stats.1, stats.2 / n, stats.3 / n)
}

// ---- image_colors_at / resistor -----------------------------------------------------------

fn mean_rgb(a: &RgbaImage, x0: u32, y0: u32, x1: u32, y1: u32) -> Rgb {
    let mut s = [0f64; 3];
    let mut n = 0f64;
    for y in y0..y1.min(a.height()) {
        for x in x0..x1.min(a.width()) {
            let p = a.get_pixel(x, y);
            for i in 0..3 {
                s[i] += p.0[i] as f64;
            }
            n += 1.0;
        }
    }
    let n = n.max(1.0);
    [(s[0] / n).round() as u8, (s[1] / n).round() as u8, (s[2] / n).round() as u8]
}

pub fn image_colors_at(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let radius = uint(args, "radius", 2, 0, 50)?;
    let (norm, _, img) = load::open(ctx, rel)?;
    let a = img.to_rgba8();
    let (w, h) = a.dimensions();
    let mut out = json!({ "path": norm, "width": w, "height": h });
    if let Some(pts) = args.get("points").and_then(Value::as_array) {
        if pts.len() > 64 {
            return Err("at most 64 points".into());
        }
        let mut res = Vec::new();
        for p in pts {
            let (x, y) = ctx::point(p).ok_or("points must be [x, y] pairs")?;
            if x < 0.0 || y < 0.0 || x >= w as f64 || y >= h as f64 {
                return Err(format!("point [{x}, {y}] is outside the {w}x{h} image"));
            }
            let (x, y) = (x as u32, y as u32);
            let c = mean_rgb(&a, x.saturating_sub(radius), y.saturating_sub(radius), x + radius + 1, y + radius + 1);
            res.push(json!({ "x": x, "y": y, "hex": color::hex(c), "name": color::name(c), "rgb": c }));
        }
        out["points"] = json!(res);
    }
    let resistor = opt_bool(args, "resistor", false);
    if let Some((x, y, bw, bh)) = region(args, w, h)? {
        let sub = image::imageops::crop_imm(&a, x, y, bw, bh).to_image();
        let px: Vec<Rgb> = sub.pixels().map(rgb).collect();
        let mean = mean_rgb(&sub, 0, 0, bw, bh);
        out["box"] = json!({
            "x": x, "y": y, "w": bw, "h": bh,
            "mean": color::describe(mean),
            "palette": color::palette(&px, 4).iter().map(|(c, s)| json!({ "hex": color::hex(*c), "name": color::name(*c), "share": r3(*s) })).collect::<Vec<_>>(),
        });
        if resistor {
            out["resistor"] = read_resistor(&sub)?;
        }
    } else if resistor {
        return Err("resistor reading needs a \"box\" around the resistor body".into());
    }
    if out.as_object().is_some_and(|o| o.len() == 3) {
        return Err("give \"points\" and/or a \"box\"/\"cell\"".into());
    }
    Ok(out)
}

/// Read colour bands from a crop of a resistor body (long axis = bands axis).
pub fn read_resistor(sub: &RgbaImage) -> Result<Value, String> {
    let (w, h) = sub.dimensions();
    let horizontal = w >= h;
    let (len, across) = if horizontal { (w, h) } else { (h, w) };
    if len < 8 {
        return Err("box is too small to read bands".into());
    }
    let a0 = across * 3 / 10;
    let a1 = (across * 7 / 10).max(a0 + 1);
    let profile: Vec<[f64; 3]> = (0..len)
        .map(|i| {
            let c = if horizontal { mean_rgb(sub, i, a0, i + 1, a1) } else { mean_rgb(sub, a0, i, a1, i + 1) };
            color::to_lab(c)
        })
        .collect();
    // Body colour: largest palette cluster along the profile.
    let prgb: Vec<Rgb> = profile.iter().map(|l| color::from_lab(*l)).collect();
    let body = color::palette(&prgb, 4).first().map(|(c, _)| color::to_lab(*c)).ok_or("empty profile")?;
    let min_run = (len as usize / 60).max(1);
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut start = None;
    for (i, l) in profile.iter().enumerate() {
        let band = color::delta_e(*l, body) > 18.0;
        match (band, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                runs.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        runs.push((s, profile.len()));
    }
    // Split runs where the colour changes sharply (adjacent bands).
    let mut split = Vec::new();
    for (s, e) in runs {
        let mut cur = s;
        for i in s + 1..e {
            if color::delta_e(profile[i], profile[i - 1]) > 25.0 && i - cur >= min_run {
                split.push((cur, i));
                cur = i;
            }
        }
        split.push((cur, e));
    }
    let bands: Vec<(usize, usize, &str, Rgb)> = split
        .into_iter()
        .filter(|(s, e)| e - s >= min_run)
        .map(|(s, e)| {
            let m = (e - s) / 4;
            let seg = &profile[s + m..(e - m).max(s + m + 1)];
            let n = seg.len() as f64;
            let l = seg.iter().fold([0.0; 3], |a, b| [a[0] + b[0], a[1] + b[1], a[2] + b[2]]);
            let c = color::from_lab([l[0] / n, l[1] / n, l[2] / n]);
            (s, e, color::nearest_band(c), c)
        })
        .collect();
    let names: Vec<&str> = bands.iter().map(|b| b.2).collect();
    let tol = |n: &str| n == "gold" || n == "silver";
    // Orientation: the tolerance band (gold/silver) is last; else the band
    // with the largest gap before it is last.
    let mut order = names.clone();
    if order.first().is_some_and(|n| tol(n)) && !order.last().is_some_and(|n| tol(n)) {
        order.reverse();
    } else if !order.last().is_some_and(|n| tol(n)) && bands.len() >= 4 {
        let gap_first = bands[1].0 - bands[0].1;
        let gap_last = bands[bands.len() - 1].0 - bands[bands.len() - 2].1;
        if gap_first > gap_last {
            order.reverse();
        }
    }
    let primary = color::decode_resistor(&order).ok();
    let mut rev = order.clone();
    rev.reverse();
    let alternative = if rev != order { color::decode_resistor(&rev).ok() } else { None };
    Ok(json!({
        "body": color::describe(color::from_lab(body)),
        "bands_found": bands.iter().map(|(s, e, n, c)| json!({ "from": s, "to": e, "colour": n, "sampled": color::hex(*c) })).collect::<Vec<_>>(),
        "reading_order": order,
        "value": primary,
        "alternative_if_reversed": alternative,
        "note": "guess from sampled colours; lighting shifts colours (red/orange/brown are easy to confuse). Check with a meter.",
    }))
}

pub fn resistor_decode(_ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let bands: Vec<&str> = args
        .get("bands")
        .and_then(Value::as_array)
        .ok_or("\"bands\" must be a list of colour names")?
        .iter()
        .map(|v| v.as_str().ok_or("band colours must be strings"))
        .collect::<Result<_, _>>()?;
    color::decode_resistor(&bands)
}

// ---- barcodes / exif / ocr ---------------------------------------------------------------

/// Write a clean PNG of `img` into a fresh job dir; returns the dir.
fn job_png(ctx: &Ctx, img: &DynamicImage) -> Result<tempfile::TempDir, String> {
    let job = ctx.job_dir()?;
    let png = load::png_bytes(&DynamicImage::ImageRgb8(img.to_rgb8()))?;
    std::fs::write(job.path().join("in.png"), png).map_err(|e| e.to_string())?;
    Ok(job)
}

/// (symbology, payload, polygon points)
pub fn zbar(ctx: &Ctx, img: &DynamicImage, qr_only: bool) -> Result<Vec<(String, String, Value)>, String> {
    exec::require(Tool::Zbarimg, "barcode reading")?;
    let job = job_png(ctx, img)?;
    let mut args: Vec<OsString> = exec::os(&["-q", "--xml"]);
    if qr_only {
        args.extend(exec::os(&["-Sdisable", "-Sqrcode.enable"]));
    }
    args.push("./in.png".into());
    let o = exec::run(ctx, Tool::Zbarimg, &args, job.path(), None)?;
    // Exit 4 = no symbols found.
    if o.status == Some(4) {
        return Ok(Vec::new());
    }
    if !o.ok() {
        return Err(format!("zbarimg failed: {}", o.stderr_text()));
    }
    let xml = String::from_utf8_lossy(&o.stdout);
    let doc = dom::parse(&xml).map_err(|e| format!("zbarimg output: {e}"))?;
    let mut out = Vec::new();
    doc.root.walk(&mut |el| {
        if el.local() == "symbol" {
            let ty = el.attr("type").unwrap_or("?").to_string();
            let mut data = String::new();
            let mut poly = Value::Null;
            for c in el.elements() {
                if c.local() == "data" {
                    data = c.text();
                }
                if c.local() == "polygon" {
                    if let Some(p) = c.attr("points") {
                        poly = json!(p);
                    }
                }
            }
            if el.attr("encoding") == Some("base64") || el.elements().any(|c| c.local() == "data" && c.attr("format") == Some("base64")) {
                data = format!("(base64) {data}");
            }
            out.push((ty, data.chars().take(4096).collect(), poly));
        }
    });
    if out.len() > 64 {
        out.truncate(64);
    }
    Ok(out)
}

pub fn code_read(ctx: &Ctx, args: &Value, qr_only: bool) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let (norm, _, img) = load::open(ctx, rel)?;
    let list = zbar(ctx, &img, qr_only)?;
    let mut untrusted = Vec::new();
    let codes: Vec<Value> = list
        .into_iter()
        .enumerate()
        .map(|(i, (ty, data, poly))| {
            untrusted.push(json!({ "source": format!("code[{i}] {ty}"), "text": data }));
            json!({ "index": i, "type": ty, "polygon": poly })
        })
        .collect();
    let mut out = json!({ "path": norm, "count": codes.len(), "codes": codes, "payloads": "in untrusted_text, by index" });
    add_untrusted(&mut out, untrusted);
    Ok(out)
}

const FREE_TEXT_KEYS: &[&str] = &[
    "comment",
    "usercomment",
    "imagedescription",
    "description",
    "title",
    "subject",
    "keywords",
    "artist",
    "creator",
    "copyright",
    "rights",
    "caption-abstract",
    "headline",
    "xpcomment",
    "xptitle",
    "xpsubject",
    "xpkeywords",
    "xpauthor",
    "label",
    "instructions",
    "notes",
    "parameters",
    "prompt",
    "workflow",
    "author",
    "by-line",
    "credit",
    "source",
    "specialinstructions",
    "transmissionreference",
];

pub fn exif_read(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let include_gps = opt_bool(args, "include_gps", false);
    let (norm, bytes) = ctx.read_input(rel)?;
    let kind = load::sniff(&bytes);
    if kind == Kind::Unknown || kind == Kind::Svg {
        return Err(format!("{norm}: not a raster image, video or PDF"));
    }
    let Some(_) = exec::find(Tool::Exiftool) else {
        let mut v = image_info(ctx, &json!({ "path": norm, "include_gps": include_gps }))?;
        v["note"] = json!("exiftool not installed; built-in EXIF reader used (fewer fields). Install exiftool for full metadata.");
        return Ok(v);
    };
    let job = ctx.job_dir()?;
    let name = format!("in.{}", kind.ext());
    std::fs::write(job.path().join(&name), &bytes).map_err(|e| e.to_string())?;
    let args = vec![
        OsString::from("-config"),
        OsString::from(""),
        OsString::from("-j"),
        OsString::from("-G1"),
        OsString::from("-q"),
        OsString::from("-q"),
        OsString::from("-api"),
        OsString::from("LargeFileSupport=0"),
        OsString::from(format!("./{name}")),
    ];
    let o = exec::run(ctx, Tool::Exiftool, &args, job.path(), None)?;
    if !o.ok() && o.stdout.is_empty() {
        return Err(format!("exiftool failed: {}", o.stderr_text()));
    }
    let v: Value = serde_json::from_slice(&o.stdout).map_err(|e| format!("exiftool output: {e}"))?;
    let rec = v.as_array().and_then(|a| a.first()).and_then(Value::as_object).ok_or("exiftool returned nothing")?;
    let mut fields = serde_json::Map::new();
    let mut untrusted = Vec::new();
    let mut gps_present = false;
    for (k, val) in rec {
        let (group, tag) = k.split_once(':').unwrap_or(("", k));
        if k == "SourceFile" || group == "System" || matches!(tag, "Directory" | "FileName" | "ExifToolVersion") {
            continue;
        }
        if k.to_ascii_lowercase().contains("gps") {
            gps_present = true;
            if !include_gps {
                continue;
            }
        }
        if let Some(s) = val.as_str() {
            if s.starts_with("(Binary data") {
                continue;
            }
            let lt = tag.to_ascii_lowercase();
            if FREE_TEXT_KEYS.contains(&lt.as_str()) || group.starts_with("PNG") || group.starts_with("XMP") || s.chars().count() > 80 {
                untrusted.push(json!({ "source": k, "text": s.chars().take(4096).collect::<String>() }));
                continue;
            }
        }
        if fields.len() < 300 {
            fields.insert(k.clone(), val.clone());
        }
    }
    let mut out = json!({
        "path": norm,
        "fields": fields,
        "gps_present": gps_present,
        "gps_note": if gps_present && !include_gps { "GPS fields hidden; pass include_gps: true to show them" } else { "" },
    });
    add_untrusted(&mut out, untrusted);
    Ok(out)
}

/// OCR with tesseract: (full text, word-block regions).
pub fn ocr(ctx: &Ctx, img: &DynamicImage) -> Result<(String, Vec<Value>), String> {
    exec::require(Tool::Tesseract, "OCR")?;
    let job = job_png(ctx, img)?;
    let args = exec::os(&["./in.png", "stdout", "--psm", "3", "tsv"]);
    let o = exec::run(ctx, Tool::Tesseract, &args, job.path(), None)?;
    if !o.ok() {
        return Err(format!("tesseract failed: {}", o.stderr_text()));
    }
    let tsv = String::from_utf8_lossy(&o.stdout);
    let mut text = String::new();
    let mut blocks: std::collections::BTreeMap<i64, (i64, i64, i64, i64, usize)> = Default::default();
    let mut last_line = (-1i64, -1i64);
    for line in tsv.lines().skip(1) {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 12 || f[0] != "5" {
            continue;
        }
        let conf: f64 = f[10].parse().unwrap_or(-1.0);
        if conf < 50.0 || f[11].trim().is_empty() {
            continue;
        }
        let n = |i: usize| f[i].parse::<i64>().unwrap_or(0);
        let (block, line_no) = (n(2), n(4));
        if (block, line_no) != last_line && !text.is_empty() {
            text.push('\n');
        } else if !text.is_empty() {
            text.push(' ');
        }
        last_line = (block, line_no);
        text.push_str(f[11]);
        let (x, y, w, h) = (n(6), n(7), n(8), n(9));
        let e = blocks.entry(block).or_insert((x, y, x + w, y + h, 0));
        *e = (e.0.min(x), e.1.min(y), e.2.max(x + w), e.3.max(y + h), e.4 + 1);
    }
    let regions = blocks.values().map(|(x0, y0, x1, y1, n)| json!({ "x": x0, "y": y0, "w": x1 - x0, "h": y1 - y0, "words": n })).collect();
    Ok((text.chars().take(20_000).collect(), regions))
}

pub fn image_ocr(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let (norm, _, img) = load::open(ctx, rel)?;
    let (t, regions) = ocr(ctx, &img)?;
    let mut out = json!({ "path": norm, "regions": regions, "text": "in untrusted_text" });
    add_untrusted(&mut out, vec![json!({ "source": "ocr", "text": t })]);
    Ok(out)
}
