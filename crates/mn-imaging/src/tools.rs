//! Tool registry: descriptions, JSON schemas, safety classes and handlers.

use crate::ctx::Ctx;
use crate::{edit, exec, see, svg};
use serde::Serialize;
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Safety {
    /// Reads project files only (may use private scratch space).
    ReadOnly,
    /// Writes a project file (output path, overwrite rules, history hook).
    StateChanging,
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolDesc {
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: Value,
    pub safety: Safety,
    /// Settings group for the gateway; always `"image"`.
    pub group: &'static str,
    /// Optional programs this tool uses (`[]` = fully in-process).
    pub needs: &'static [&'static str],
}

pub type Handler = fn(&Ctx, &Value) -> Result<Value, String>;

fn s(desc: &str) -> Value {
    json!({ "type": "string", "description": desc })
}
fn n(desc: &str) -> Value {
    json!({ "type": "number", "description": desc })
}
fn b(desc: &str) -> Value {
    json!({ "type": "boolean", "description": desc })
}
fn e(vals: &[&str], desc: &str) -> Value {
    json!({ "type": "string", "enum": vals, "description": desc })
}
fn pt(desc: &str) -> Value {
    json!({ "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2, "description": desc })
}
fn bx(desc: &str) -> Value {
    json!({ "type": "object", "description": desc, "properties": { "x": {"type": "number"}, "y": {"type": "number"}, "w": {"type": "number"}, "h": {"type": "number"} }, "required": ["x", "y", "w", "h"] })
}

fn schema(props: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": props, "required": required, "additionalProperties": false })
}

/// Merge extra properties into a base property map.
fn with(mut base: Value, extra: Value) -> Value {
    if let (Some(a), Some(b)) = (base.as_object_mut(), extra.as_object()) {
        for (k, v) in b {
            a.insert(k.clone(), v.clone());
        }
    }
    base
}

fn path_p() -> Value {
    s("Project-relative path of the input file")
}
fn out_props() -> Value {
    json!({
        "path": path_p(),
        "output": s("Project-relative output path; the extension picks the format (.png .jpg .webp .bmp .tif .gif)"),
        "overwrite": b("Replace output if it exists (default false)"),
        "format": e(&["png", "jpeg", "webp", "bmp", "tiff", "gif"], "Force a format (must match the extension)"),
        "quality": n("JPEG quality 1-100 (default 90)"),
    })
}
fn region_props() -> Value {
    json!({
        "cell": s("Grid cell like \"C2\" (letter = column from the left, number = row from the top)"),
        "rows": n("Grid rows for cell (default 3)"),
        "cols": n("Grid columns for cell (default 3)"),
        "box": bx("Pixel box {x, y, w, h}"),
        "box_pct": bx("Box in percent of width/height {x, y, w, h}"),
    })
}
fn svg_out_props() -> Value {
    json!({
        "path": s("Project-relative .svg file"),
        "output": s("Output .svg path (default: same file, which needs overwrite: true)"),
        "overwrite": b("Replace the output if it exists (default false)"),
        "selector": s("#id, tag, .class, tag.class or tag#id"),
    })
}

/// Every tool with its handler. The gateway registers these.
pub fn tools() -> Vec<(ToolDesc, Handler)> {
    use Safety::*;
    let t = |name, description, input_schema, safety, needs, h: Handler| {
        (ToolDesc { name, description, input_schema, safety, group: "image", needs }, h)
    };
    vec![
        // ---- seeing / context ----
        t(
            "image_tools_status",
            "Which optional image programs are installed (ImageMagick, exiftool, potrace, rsvg-convert, zbarimg, ffmpeg, tesseract, pdftoppm).",
            schema(json!({}), &[]),
            ReadOnly,
            &[],
            |_, _| Ok(exec::status()),
        ),
        t(
            "image_info",
            "Basic facts about an image, SVG or video: format, size, colour type, alpha, DPI, file size, EXIF summary (camera, date, orientation, whether GPS is present), GIF frame count. Metadata text comes back in untrusted_text.",
            schema(json!({ "path": path_p(), "include_gps": b("Include GPS coordinates (default false: only says whether GPS is present)") }), &["path"]),
            ReadOnly,
            &["ffprobe (videos only)"],
            see::image_info,
        ),
        t(
            "image_describe",
            "Deterministic description for models that cannot see well: palette with colour names, brightness/contrast/sharpness labels, edge density, 3x3 layout (busy vs empty), barcodes, OCR when available, and a guess of the image kind (screenshot, photo, diagram, PCB, schematic, 3D render).",
            schema(json!({ "path": path_p(), "colors": n("Palette size 1-10 (default 5)") }), &["path"]),
            ReadOnly,
            &["zbarimg (optional)", "tesseract (optional)"],
            see::image_describe,
        ),
        t(
            "image_tiles",
            "Split an image into a labelled grid (A1, B1, ... ; letter = column, number = row) and return small PNG tiles (base64) or write them to a private temp folder, so a small vision model can look at parts.",
            schema(json!({
                "path": path_p(),
                "rows": n("1-12 (default 3)"), "cols": n("1-12 (default 3)"),
                "tile_px": n("Longest side of each tile, 32-1024 (default 384)"),
                "overlap_pct": n("Overlap between tiles 0-25 (default 0)"),
                "mode": e(&["base64", "temp"], "Return base64 (default) or write to a temp folder outside the project"),
                "max_bytes": n("Cap on total base64 size; tiles shrink to fit"),
            }), &["path"]),
            ReadOnly,
            &[],
            see::image_tiles,
        ),
        t(
            "image_zoom",
            "Crop a region (grid cell, pixel box or percent box) and upscale it for a closer look. Returns base64 PNG.",
            schema(with(region_props(), json!({ "path": path_p(), "size": n("Longest side of the result, 32-2048 (default 512)"), "pixelated": b("Nearest-neighbour upscale (default false)") })), &["path"]),
            ReadOnly,
            &[],
            see::image_zoom,
        ),
        t(
            "image_grid_overlay",
            "Draw labelled grid lines (A1...) on a copy of the image so a model can refer to \"cell C2\". Returns base64 PNG and each cell's pixel box.",
            schema(json!({ "path": path_p(), "rows": n("1-12 (default 4)"), "cols": n("1-12 (default 4)"), "max_side": n("Preview size 128-4096 (default 1600)") }), &["path"]),
            ReadOnly,
            &[],
            see::image_grid_overlay,
        ),
        t(
            "image_compare",
            "Compare two images: size difference, percent of changed pixels, SSIM score, bounding boxes of changed regions, optional diff image.",
            schema(json!({ "a": s("First image"), "b": s("Second image"), "threshold": n("Per-channel difference counted as a change, 0-255 (default 24)"), "diff_image": b("Return a red-on-grey diff image (default false)") }), &["a", "b"]),
            ReadOnly,
            &[],
            see::image_compare,
        ),
        t(
            "image_measure",
            "Measure in an image: distance and angle between two points, pixel-to-mm with a reference (two points and their real distance, px_per_mm or dpi), and area of a colour blob (flood from a seed point or matching a colour).",
            schema(json!({
                "path": s("Image (needed for blob)"),
                "p1": pt("[x, y]"), "p2": pt("[x, y]"),
                "reference": { "type": "object", "description": "{p1, p2, mm} or {px_per_mm} or {dpi}", "properties": { "p1": pt("[x,y]"), "p2": pt("[x,y]"), "mm": {"type": "number"}, "px_per_mm": {"type": "number"}, "dpi": {"type": "number"} } },
                "blob": { "type": "object", "description": "{seed: [x,y]} or {color: \"#rrggbb\"}, optional tolerance (delta E, default 12)", "properties": { "seed": pt("[x,y]"), "color": {"type": "string"}, "tolerance": {"type": "number"} } },
            }), &[]),
            ReadOnly,
            &[],
            see::image_measure,
        ),
        t(
            "image_colors_at",
            "Sample colours at points or in a box (hex and plain name). With resistor: true and a box around a resistor body, reads the colour bands and decodes the value (a guess).",
            schema(with(region_props(), json!({ "path": path_p(), "points": { "type": "array", "items": pt("[x, y]"), "description": "Up to 64 points" }, "radius": n("Average over (2r+1)^2 pixels, 0-50 (default 2)"), "resistor": b("Read resistor colour bands in the box") })), &["path"]),
            ReadOnly,
            &[],
            see::image_colors_at,
        ),
        t(
            "resistor_decode",
            "Decode resistor colour bands (3 to 6 names, first band first) into ohms, tolerance and temperature coefficient.",
            schema(json!({ "bands": { "type": "array", "items": { "type": "string" }, "minItems": 3, "maxItems": 6 } }), &["bands"]),
            ReadOnly,
            &[],
            see::resistor_decode,
        ),
        t(
            "qr_read",
            "Read QR codes in an image. Payloads come back in untrusted_text.",
            schema(json!({ "path": path_p() }), &["path"]),
            ReadOnly,
            &["zbarimg"],
            |c, a| see::code_read(c, a, true),
        ),
        t(
            "barcode_read",
            "Read barcodes and QR codes (EAN, UPC, Code 128, Code 39, QR, ...). Payloads come back in untrusted_text.",
            schema(json!({ "path": path_p() }), &["path"]),
            ReadOnly,
            &["zbarimg"],
            |c, a| see::code_read(c, a, false),
        ),
        t(
            "exif_read",
            "Full metadata via exiftool (filtered; GPS hidden unless include_gps). Free-text fields come back in untrusted_text. Falls back to a built-in EXIF reader.",
            schema(json!({ "path": path_p(), "include_gps": b("Show GPS fields (default false)") }), &["path"]),
            ReadOnly,
            &["exiftool (optional)"],
            see::exif_read,
        ),
        t(
            "image_ocr",
            "Read text in an image with tesseract. Text comes back in untrusted_text with word-block regions.",
            schema(json!({ "path": path_p() }), &["path"]),
            ReadOnly,
            &["tesseract"],
            see::image_ocr,
        ),
        t(
            "svg_inspect",
            "Structure of an SVG: size, viewBox, units, node and element counts, each shape's tag, id, class, fill, stroke, geometry and bounding box. Text, title and desc come back in untrusted_text. Reports what the sanitizer removed.",
            schema(json!({ "path": s("Project-relative .svg"), "max_elements": n("1-1000 (default 150)") }), &["path"]),
            ReadOnly,
            &[],
            svg::inspect::svg_inspect,
        ),
        t(
            "svg_preview",
            "Render an SVG to a base64 PNG for viewing (sanitized first).",
            schema(json!({ "path": s("Project-relative .svg"), "size": n("Longest side 32-1024 (default 512)"), "renderer": e(&["auto", "resvg", "rsvg"], "auto: rsvg-convert for text, else resvg"), "background": s("#rrggbb (default transparent)") }), &["path"]),
            ReadOnly,
            &["rsvg-convert (optional, for text)"],
            svg::render::svg_preview,
        ),
        // ---- editing ----
        t(
            "image_convert",
            "Convert an image to PNG, JPEG, WebP, BMP, TIFF or GIF. HEIC, AVIF, PSD and ICO are read through ImageMagick under a strict policy.",
            schema(out_props(), &["path", "output"]),
            StateChanging,
            &["magick (only for HEIC/AVIF/PSD/ICO input)"],
            edit::image_convert,
        ),
        t(
            "image_resize",
            "Resize: fit inside width x height (keeps aspect), fill (crop to fill), exact, or percent.",
            schema(with(out_props(), json!({ "width": n("px"), "height": n("px"), "percent": n("1-1000"), "mode": e(&["fit", "fill", "exact"], "default fit"), "filter": e(&["lanczos", "triangle", "nearest", "catmullrom"], "default lanczos") })), &["path", "output"]),
            StateChanging,
            &[],
            edit::image_resize,
        ),
        t(
            "image_crop",
            "Crop to a pixel box, percent box or grid cell.",
            schema(with(out_props(), region_props()), &["path", "output"]),
            StateChanging,
            &[],
            edit::image_crop,
        ),
        t(
            "image_rotate",
            "Rotate clockwise by any angle (90/180/270 are lossless in pixels; others expand the canvas), and/or apply the EXIF orientation (auto_orient).",
            schema(with(out_props(), json!({ "degrees": n("Clockwise, -360..360"), "auto_orient": b("Apply EXIF orientation first"), "background": s("#rrggbb for uncovered corners (default transparent or white)") })), &["path", "output"]),
            StateChanging,
            &[],
            edit::image_rotate,
        ),
        t(
            "image_flip",
            "Mirror horizontally or vertically.",
            schema(with(out_props(), json!({ "direction": e(&["horizontal", "vertical"], "default horizontal") })), &["path", "output"]),
            StateChanging,
            &[],
            edit::image_flip,
        ),
        t(
            "image_adjust",
            "Apply adjustments in order: brightness/contrast (-100..100), gamma (0.1-5), saturation (0-4), hue (-180..180), levels {black, white}, grayscale, threshold (0-255), invert, sharpen (0.1-10), blur (sigma 0.1-30), denoise (median 3x3).",
            schema(
                with(out_props(), json!({ "ops": { "type": "array", "maxItems": 20, "items": { "type": "object", "properties": { "op": { "type": "string", "enum": edit::ADJUST_OPS }, "value": {"type": "number"}, "black": {"type": "number"}, "white": {"type": "number"} }, "required": ["op"] } } })),
                &["path", "output", "ops"],
            ),
            StateChanging,
            &[],
            edit::image_adjust,
        ),
        t(
            "image_annotate",
            "Draw marks on a copy: rect {x,y,w,h}, circle {cx,cy,r}, line/arrow {from,to}, cross {x,y,r}, text/label {x,y,text,scale}. Colours: red, green, blue, yellow, orange, magenta, cyan, white, black. Built-in bitmap font. Good for marking up PCB photos.",
            schema(
                with(out_props(), json!({ "shapes": { "type": "array", "maxItems": 200, "items": { "type": "object", "properties": {
                    "type": { "type": "string", "enum": ["rect", "circle", "line", "arrow", "cross", "text", "label"] },
                    "x": {"type": "number"}, "y": {"type": "number"}, "w": {"type": "number"}, "h": {"type": "number"},
                    "cx": {"type": "number"}, "cy": {"type": "number"}, "r": {"type": "number"},
                    "from": pt("[x,y]"), "to": pt("[x,y]"),
                    "text": {"type": "string", "maxLength": 80}, "scale": {"type": "number"},
                    "color": { "type": "string", "enum": crate::draw::COLOURS }, "width": {"type": "number"}
                }, "required": ["type"] } } })),
                &["path", "output", "shapes"],
            ),
            StateChanging,
            &[],
            edit::image_annotate,
        ),
        t(
            "image_strip_metadata",
            "Remove EXIF/XMP/GPS/comments for privacy. PNG and JPEG are stripped losslessly (pixels untouched); other formats are re-encoded.",
            schema(json!({ "path": path_p(), "output": s("Output path"), "overwrite": b("Replace output if it exists"), "keep_icc": b("Keep the colour profile (default true)") }), &["path", "output"]),
            StateChanging,
            &[],
            edit::image_strip_metadata,
        ),
        t(
            "image_optimize",
            "Make an image file smaller: drop unused channels, recompress PNG at best compression or JPEG at a quality, strip metadata. Keeps whichever result is smaller.",
            schema(out_props(), &["path", "output"]),
            StateChanging,
            &[],
            edit::image_optimize,
        ),
        t(
            "image_montage",
            "Combine 2-36 images into a contact sheet with file-name labels.",
            schema(json!({
                "inputs": { "type": "array", "items": { "type": "string" }, "minItems": 2, "maxItems": 36 },
                "output": s("Output path"), "overwrite": b("Replace output"), "format": e(&["png", "jpeg", "webp", "bmp", "tiff", "gif"], ""), "quality": n("JPEG quality"),
                "cols": n("Columns (default square-ish)"), "tile_px": n("32-1024 (default 256)"), "gap_px": n("0-64 (default 8)"), "labels": b("default true"), "background": s("#rrggbb (default white)"),
            }), &["inputs", "output"]),
            StateChanging,
            &[],
            edit::image_montage,
        ),
        t(
            "image_trace",
            "Trace a bitmap to SVG paths with potrace (black-and-white after a threshold). Good for logos and laser cutting.",
            schema(json!({
                "path": path_p(), "output": s("Output .svg"), "overwrite": b("Replace output"),
                "threshold": n("0-255 (default 128): darker pixels are traced"), "invert": b("Trace light areas instead"),
                "turdsize": n("Ignore specks up to this many pixels (default 2)"), "alphamax": n("Corner smoothness 0-1.33 (default 1)"), "opttolerance": n("Curve optimisation 0-5 (default 0.2)"),
            }), &["path", "output"]),
            StateChanging,
            &["potrace"],
            edit::image_trace,
        ),
        t(
            "image_remove_background",
            "Basic background removal: makes the plain background connected to the image edges transparent (flood fill by colour distance). Not for busy backgrounds.",
            schema(json!({ "path": path_p(), "output": s("Output .png/.webp/.tif/.gif"), "overwrite": b("Replace output"), "tolerance": n("Colour distance (delta E) 1-60, default 12") }), &["path", "output"]),
            StateChanging,
            &[],
            edit::image_remove_background,
        ),
        t(
            "video_frame",
            "Save one frame of a video (mp4, mov, webm/mkv, avi) at a time in seconds.",
            schema(json!({ "path": s("Video file"), "output": s("Output image path"), "overwrite": b("Replace output"), "time_s": n("Seconds from the start (default 0)"), "quality": n("JPEG quality") }), &["path", "output"]),
            StateChanging,
            &["ffmpeg"],
            edit::video_frame,
        ),
        t(
            "pdf_page_to_image",
            "Render one PDF page to an image with pdftoppm.",
            schema(json!({ "path": s("PDF file"), "output": s("Output image path"), "overwrite": b("Replace output"), "page": n("1-based page (default 1)"), "dpi": n("36-300 (default 150)"), "quality": n("JPEG quality") }), &["path", "output"]),
            StateChanging,
            &["pdftoppm"],
            edit::pdf_page_to_image,
        ),
        // ---- SVG editing ----
        t(
            "svg_set_attr",
            "Set (or with value null, remove) an attribute on elements matched by a selector. Event handlers and external links are refused.",
            schema(with(svg_out_props(), json!({ "attr": s("Attribute name"), "value": { "type": ["string", "number", "null"] } })), &["path", "selector", "attr"]),
            StateChanging,
            &[],
            svg::edit::svg_set_attr,
        ),
        t(
            "svg_add_shape",
            "Add a rect, circle, ellipse, line, polyline, polygon, path, text or group with validated attributes and style.",
            schema(
                json!({
                    "path": s("Project-relative .svg"), "output": s("Output .svg (default same file; needs overwrite)"), "overwrite": b("Replace output"),
                    "shape": e(&["rect", "circle", "ellipse", "line", "polyline", "polygon", "path", "text", "g"], ""),
                    "attrs": { "type": "object", "description": "Geometry: rect x,y,width,height,rx,ry; circle cx,cy,r; ellipse cx,cy,rx,ry; line x1,y1,x2,y2; polyline/polygon points [[x,y],...]; path d; text x,y,text" },
                    "style": { "type": "object", "description": "fill, stroke, stroke_width, opacity, fill_opacity, stroke_opacity, font_family, font_size, font_weight, text_anchor, stroke_linecap, stroke_linejoin, stroke_dasharray" },
                    "id": s("New element id"), "class": s("Class names"), "transform": s("SVG transform"), "parent": s("Selector of the parent (default root)"),
                }),
                &["path", "shape"],
            ),
            StateChanging,
            &[],
            svg::edit::svg_add_shape,
        ),
        t(
            "svg_remove",
            "Remove elements matched by a selector (never the root).",
            schema(svg_out_props(), &["path", "selector"]),
            StateChanging,
            &[],
            svg::edit::svg_remove,
        ),
        t(
            "svg_move",
            "Move elements by dx, dy (in the parent's units).",
            schema(with(svg_out_props(), json!({ "dx": n(""), "dy": n("") })), &["path", "selector"]),
            StateChanging,
            &[],
            |c, a| svg::edit::svg_transform(c, a, "translate"),
        ),
        t(
            "svg_scale",
            "Scale elements by sx, sy (sy defaults to sx), optionally about a centre cx, cy.",
            schema(with(svg_out_props(), json!({ "sx": n(""), "sy": n(""), "cx": n(""), "cy": n("") })), &["path", "selector", "sx"]),
            StateChanging,
            &[],
            |c, a| svg::edit::svg_transform(c, a, "scale"),
        ),
        t(
            "svg_rotate",
            "Rotate elements by degrees (clockwise on screen) about cx, cy (default 0, 0).",
            schema(with(svg_out_props(), json!({ "degrees": n(""), "cx": n(""), "cy": n("") })), &["path", "selector", "degrees"]),
            StateChanging,
            &[],
            |c, a| svg::edit::svg_transform(c, a, "rotate"),
        ),
        t(
            "svg_set_style",
            "Set style properties (fill, stroke, stroke_width, opacity, fonts...) on matched elements.",
            schema(
                with(svg_out_props(), json!({
                    "fill": s(""), "stroke": s(""), "stroke_width": n(""), "opacity": n("0-1"), "fill_opacity": n("0-1"), "stroke_opacity": n("0-1"),
                    "font_family": s(""), "font_size": n(""), "font_weight": s(""), "text_anchor": e(&["start", "middle", "end"], ""),
                    "stroke_linecap": e(&["butt", "round", "square"], ""), "stroke_linejoin": e(&["miter", "round", "bevel"], ""), "stroke_dasharray": s(""),
                })),
                &["path", "selector"],
            ),
            StateChanging,
            &[],
            svg::edit::svg_set_style,
        ),
        t(
            "svg_text_replace",
            "Replace literal text inside text, tspan, title and desc elements (optionally only under a selector).",
            schema(with(svg_out_props(), json!({ "find": s("Literal text"), "replace": s("Replacement") })), &["path", "find", "replace"]),
            StateChanging,
            &[],
            svg::edit::svg_text_replace,
        ),
        t(
            "svg_optimize",
            "Safe SVG clean-up: remove comments, metadata, Inkscape/Sodipodi data, empty groups; unwrap plain groups; round numbers. Rendered before and after; written only if the pixels match.",
            schema(json!({ "path": s("Project-relative .svg"), "output": s("Output .svg (default same file; needs overwrite)"), "overwrite": b("Replace output"), "decimals": n("1-8 (default 3)") }), &["path"]),
            StateChanging,
            &[],
            svg::optimize::svg_optimize,
        ),
        t(
            "svg_render",
            "Render an SVG to a PNG/JPEG/WebP file at a size (sanitized first).",
            schema(json!({ "path": s("Project-relative .svg"), "output": s("Output image path"), "overwrite": b("Replace output"), "width": n("px"), "height": n("px"), "renderer": e(&["auto", "resvg", "rsvg"], ""), "background": s("#rrggbb") }), &["path", "output"]),
            StateChanging,
            &["rsvg-convert (optional, for text)"],
            svg::render::svg_render,
        ),
        t(
            "svg_to_scad",
            "Convert SVG shapes (paths, rects, circles, ellipses, polygons) to an OpenSCAD polygon() module in mm, flattening curves within a tolerance; optional linear_extrude. Returns the code; writes it when output is given.",
            schema(json!({
                "path": s("Project-relative .svg"), "output": s("Output .scad (optional)"), "overwrite": b("Replace output"),
                "tolerance_mm": n("Curve flattening tolerance 0.001-5 (default 0.05)"), "mm_per_unit": n("Override the scale (default from width/viewBox)"),
                "flip_y": b("Flip y (default true; SVG y points down)"), "extrude_mm": n("Wrap in linear_extrude(height)"), "module": s("Module name (default svg_shape)"),
            }), &["path"]),
            StateChanging,
            &[],
            svg::scad::svg_to_scad,
        ),
        t(
            "svg_template",
            "Generate maker SVGs in exact mm: ruler, grid_paper, pinout (header with labels), box_diagram (labelled boxes and arrows), callout, title_block, panel (enclosure cut-out layout with circle/rect holes). Returns the SVG; writes it when output is given.",
            schema(json!({
                "kind": e(svg::template::KINDS, ""),
                "params": { "type": "object", "description": "ruler: length_mm, height_mm | grid_paper: width_mm, height_mm, spacing_mm, major_every | pinout: pins, rows (1|2), pitch_mm, labels[], title | box_diagram: boxes[], cols, box_w_mm, box_h_mm, gap_mm, edges [[from,to]] or chain | callout: width_mm, height_mm, target [x,y], label_at [x,y], text, font_size_mm | title_block: title, author, date, revision, scale, sheet, width_mm | panel: width_mm, height_mm, corner_radius_mm, holes [{shape: circle|rect, x, y, d | w, h, r, label}], show_labels, origin (top-left|bottom-left)" },
                "output": s("Output .svg (optional)"), "overwrite": b("Replace output"),
            }), &["kind"]),
            StateChanging,
            &[],
            svg::template::svg_template,
        ),
    ]
}

/// Call a tool by name (convenience for tests and simple hosts).
pub fn call(ctx: &Ctx, name: &str, args: &Value) -> Result<Value, String> {
    crate::ctx::obj(args)?;
    let (_, h) = tools().into_iter().find(|(d, _)| d.name == name).ok_or_else(|| format!("unknown tool {name:?}"))?;
    h(ctx, args)
}
