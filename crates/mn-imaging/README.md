# mn-imaging

Deterministic image and SVG tools for AI models, small local models in particular, and for people.
The code does the seeing, measuring and editing. The model only picks an operation and its numbers.

## Registering

```rust
use mn_imaging::{tools, Ctx, Safety};

let ctx = Ctx::new(project_root)
    .with_policy(policy)                 // mn_privacy::Policy for this project
    .with_on_write(|w| history.record(&w.rel, w.previous.as_deref()))
    .with_work_dir(private_scratch_dir); // outside the project

for (desc, handler) in tools() {
    // desc.name, desc.description, desc.input_schema, desc.safety (ReadOnly | StateChanging),
    // desc.group == "image", desc.needs (optional CLIs)
    // handler: fn(&Ctx, &serde_json::Value) -> Result<serde_json::Value, String>
}
```

`mn_imaging::call(&ctx, name, &args)` dispatches by name.

Any result can carry `untrusted_text: [{source, text}]` plus `untrusted_note`. This holds text found
inside files: EXIF/XMP/PNG text, SVG `<text>`/`<title>`/`<desc>`, QR and barcode payloads, and OCR.
Run it through the injection guard before a model reads it. That text never appears in other fields.

## Tools

R = ReadOnly, W = StateChanging (takes `output`, `overwrite`).

| Tool | Class | Needs | What it does |
|---|---|---|---|
| `image_tools_status` | R | none | Lists which optional programs are installed |
| `image_info` | R | ffprobe (video only) | Reports format, size, colour type, alpha, DPI, bytes, EXIF summary (GPS present yes/no; coordinates only with `include_gps`), GIF frames, SVG size, video streams |
| `image_describe` | R | zbarimg, tesseract (optional) | Gives the palette (k-means in Lab, named colours), brightness/contrast/sharpness with labels, edge density, a 3x3 layout, codes, OCR, and a kind guess with confidence |
| `image_tiles` | R | none | Splits the image into a labelled grid (A1.., letter = column), as base64 PNG tiles or files in a private temp folder |
| `image_zoom` | R | none | Crops by cell, pixel box or percent box and upscales the result |
| `image_grid_overlay` | R | none | Draws labelled grid lines on a preview copy and returns the cell boxes |
| `image_compare` | R | none | Reports changed %, SSIM and changed-region boxes, with an optional diff image |
| `image_measure` | R | none | Measures distance and angle, converts px to mm (reference points, px_per_mm or dpi), and finds blob area (seed flood or colour match) |
| `image_colors_at` | R | none | Samples colours at points or in a box. With `resistor: true` it reads resistor bands and decodes the value |
| `resistor_decode` | R | none | Decodes 3 to 6 colour bands into ohms, tolerance and tempco |
| `qr_read` | R | zbarimg | Reads QR codes. Payloads go in `untrusted_text` |
| `barcode_read` | R | zbarimg | Reads all symbologies. Payloads go in `untrusted_text` |
| `exif_read` | R | exiftool (optional) | Returns filtered metadata. GPS is hidden by default and free text goes in `untrusted_text`. Without exiftool it falls back to the built-in reader |
| `image_ocr` | R | tesseract | Returns text (untrusted) and word-block regions |
| `svg_inspect` | R | none | Reports size, viewBox, units, node counts, and each shape with fill/stroke/geometry/bbox (user units). Text is untrusted. Lists what the sanitizer removed |
| `svg_preview` | R | rsvg-convert (optional, text) | Renders the SVG to a base64 PNG |
| `image_convert` | W | magick (HEIC/AVIF/PSD/ICO input only) | Converts to PNG, JPEG, WebP, BMP, TIFF or GIF |
| `image_resize` | W | none | Resizes by fit, fill, exact or percent |
| `image_crop` | W | none | Crops to a box, percent box or cell |
| `image_rotate` | W | none | Rotates by any angle clockwise. `auto_orient` applies the EXIF orientation |
| `image_flip` | W | none | Flips horizontally or vertically |
| `image_adjust` | W | none | Applies brightness, contrast, gamma, saturation, hue, levels, grayscale, threshold, invert, sharpen, blur and denoise, in order |
| `image_annotate` | W | none | Draws rect, circle, line, arrow, cross, text and label marks in fixed colours, using a built-in bitmap font |
| `image_strip_metadata` | W | none | Strips PNG/JPEG losslessly. Other formats are re-encoded |
| `image_optimize` | W | none | Drops unused channels, recompresses at best compression, strips metadata, and keeps the smaller result |
| `image_montage` | W | none | Builds a contact sheet from 2 to 36 images with file-name labels |
| `image_trace` | W | potrace | Traces a bitmap to SVG after a threshold. The output is sanitized |
| `image_remove_background` | W | none | Basic removal: flood fill from the edges by colour distance |
| `video_frame` | W | ffmpeg | Grabs a frame at a given time from mp4/mov/webm/mkv/avi |
| `pdf_page_to_image` | W | pdftoppm | Renders one page, 36 to 300 dpi, capped at 8192 px |
| `svg_set_attr` | W | none | Sets or removes an attribute by selector (`#id`, `tag`, `.class`, `tag.class`, `tag#id`) |
| `svg_add_shape` | W | none | Adds rect, circle, ellipse, line, polyline, polygon, path, text or g, with validated attributes and style |
| `svg_remove` | W | none | Removes matched elements. The root cannot be removed |
| `svg_move` / `svg_scale` / `svg_rotate` | W | none | Prepends a transform |
| `svg_set_style` | W | none | Merges validated style properties |
| `svg_text_replace` | W | none | Replaces literal text in text, tspan, title and desc |
| `svg_optimize` | W | none | Removes comments, metadata, inkscape/sodipodi data and empty groups, unwraps plain groups and rounds numbers. Renders before and after and writes only if the pixels match |
| `svg_render` | W | rsvg-convert (optional, text) | Renders the SVG to a PNG, JPEG or WebP file |
| `svg_to_scad` | W | none | Converts paths, rects, circles, ellipses and polygons to an OpenSCAD `polygon()` module in mm, with curves flattened within a tolerance. `linear_extrude` is optional |
| `svg_template` | W | none | Generates ruler, grid_paper, pinout, box_diagram, callout, title_block and panel (enclosure cut-outs) in exact mm |

`svg_template` and `svg_to_scad` return their text and write a file only when you give `output`.

## Safety

- **Paths.** Every path is project-relative and goes through `Policy::resolve`, which is symlink-aware,
  plus an extra deny list: `.git`, `.maker/ai`, `.maker/keys`, `.maker/secrets`, `.maker/vault` and `.env*`.
  Paths with `..` or any component starting with `-` are refused.
- **Inputs.** Files are capped at 50 MB and decoded images at 100 MP, with a 16384 px side limit. The format
  comes from the magic bytes, not the extension.
- **Writes.** A tool never overwrites without `overwrite: true`. It writes a temp file and renames it into place.
  `on_write` receives the previous bytes. With no hook installed, the tool keeps a one-time `<file>.orig`.
- **External programs.** They are found on `PATH` at run time (cached) and run without a shell. The argv is
  fixed, built from validated enums and numbers. Each runs in a fresh private job dir with copied, sniffed
  inputs named `./in.<ext>`. The environment is cleared down to PATH, HOME and TMPDIR (set to the job dir),
  and the child is killed when its timeout (default 60 s) expires.
- **ImageMagick.** It runs with `MAGICK_CONFIGURE_PATH` pointing to a private strict `policy.xml`
  ([`exec::MAGICK_POLICY`](src/exec.rs)). That policy denies URL, HTTP(S), FTP, MVG, MSL, TEXT, LABEL,
  EPHEMERAL, PS/EPS/PDF/XPS, SVG and every delegate, as well as `@` path indirection. Its limits are
  memory 256 MiB, map 512 MiB, 16 KP per side, area 128 MP, disk 1 GiB and time 60 s. Every input
  gets an explicit coder prefix. zbarimg loads images through ImageMagick, so it runs under the same policy.
- **SVG.** Before any parse, render or edit, and again before writing, the sanitizer drops:
  - `script`, `foreignObject`, `iframe`/`embed`/`object` and similar elements
  - `on*` attributes, `xml:base` and DOCTYPE/processing instructions
  - external `href`, `src` and `url()` (only `#id` stays, plus `data:image/{png,jpeg,gif,webp}` on `<image>`)
  - `<use>` pointing outside the document, and animations of `href`, `on*` or `style`
  - `@import`, `expression()` and `javascript:` in CSS

  The XML parser never expands custom entities, so entity bombs and XXE are refused. resvg is set up
  never to load files.

## Tests

`cargo test -p mn-imaging`. All fixtures are generated in temp dirs. Tests that need a CLI skip
themselves when it is missing; one example is QR, which needs `qrencode` plus `zbarimg`.
