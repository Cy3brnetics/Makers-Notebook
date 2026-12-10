//! Format sniffing (magic bytes), capped decoding and encoding.

use crate::ctx::Ctx;
use base64::Engine;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbaImage};
use std::io::Cursor;

/// What the bytes are, by magic number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Png,
    Jpeg,
    Gif,
    Webp,
    Bmp,
    Tiff,
    Svg,
    Pdf,
    Heic,
    Avif,
    Psd,
    Ico,
    Mp4,
    Mov,
    Webm,
    Avi,
    Unknown,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Png => "png",
            Kind::Jpeg => "jpeg",
            Kind::Gif => "gif",
            Kind::Webp => "webp",
            Kind::Bmp => "bmp",
            Kind::Tiff => "tiff",
            Kind::Svg => "svg",
            Kind::Pdf => "pdf",
            Kind::Heic => "heic",
            Kind::Avif => "avif",
            Kind::Psd => "psd",
            Kind::Ico => "ico",
            Kind::Mp4 => "mp4",
            Kind::Mov => "mov",
            Kind::Webm => "webm",
            Kind::Avi => "avi",
            Kind::Unknown => "unknown",
        }
    }

    /// File extension used inside job dirs.
    pub fn ext(self) -> &'static str {
        match self {
            Kind::Jpeg => "jpg",
            Kind::Tiff => "tif",
            Kind::Unknown => "bin",
            k => k.name(),
        }
    }

    /// Decodable in-process by the `image` crate.
    pub fn image_format(self) -> Option<ImageFormat> {
        Some(match self {
            Kind::Png => ImageFormat::Png,
            Kind::Jpeg => ImageFormat::Jpeg,
            Kind::Gif => ImageFormat::Gif,
            Kind::Webp => ImageFormat::WebP,
            Kind::Bmp => ImageFormat::Bmp,
            Kind::Tiff => ImageFormat::Tiff,
            _ => return None,
        })
    }

    /// Raster formats ImageMagick may decode for us (explicit coder prefix).
    pub fn magick_coder(self) -> Option<&'static str> {
        Some(match self {
            Kind::Heic => "heic",
            Kind::Avif => "avif",
            Kind::Psd => "psd",
            Kind::Ico => "ico",
            k => return k.image_format().map(|_| k.name()),
        })
    }

    pub fn is_video(self) -> bool {
        matches!(self, Kind::Mp4 | Kind::Mov | Kind::Webm | Kind::Avi)
    }
}

/// Identify bytes by magic number.
pub fn sniff(b: &[u8]) -> Kind {
    let s = |p: &[u8]| b.starts_with(p);
    if s(b"\x89PNG\r\n\x1a\n") {
        return Kind::Png;
    }
    if s(&[0xFF, 0xD8, 0xFF]) {
        return Kind::Jpeg;
    }
    if s(b"GIF87a") || s(b"GIF89a") {
        return Kind::Gif;
    }
    if b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        return Kind::Webp;
    }
    if b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"AVI " {
        return Kind::Avi;
    }
    if s(b"BM") && b.len() > 26 {
        return Kind::Bmp;
    }
    if s(b"II*\0") || s(b"MM\0*") {
        return Kind::Tiff;
    }
    if s(b"%PDF-") {
        return Kind::Pdf;
    }
    if s(b"8BPS") {
        return Kind::Psd;
    }
    if s(&[0, 0, 1, 0]) && b.len() > 6 {
        return Kind::Ico;
    }
    if s(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Kind::Webm;
    }
    if b.len() >= 12 && &b[4..8] == b"ftyp" {
        let brand = &b[8..12];
        return match brand {
            b"heic" | b"heix" | b"mif1" | b"msf1" | b"heim" | b"heis" | b"hevc" => Kind::Heic,
            b"avif" | b"avis" => Kind::Avif,
            b"qt  " => Kind::Mov,
            _ => Kind::Mp4,
        };
    }
    // SVG: text, possibly with BOM, XML decl, comments, doctype before <svg.
    let head = &b[..b.len().min(4096)];
    if let Ok(t) = std::str::from_utf8(head).or_else(|e| std::str::from_utf8(&head[..e.valid_up_to()])) {
        let t = t.trim_start_matches('\u{feff}').trim_start();
        if (t.starts_with('<')) && t.contains("<svg") {
            return Kind::Svg;
        }
    }
    Kind::Unknown
}

/// Decode a raster image in-process, enforcing the size caps.
pub fn decode(ctx: &Ctx, bytes: &[u8]) -> Result<DynamicImage, String> {
    decode_with_orientation(ctx, bytes).map(|(img, _)| img)
}

/// As [`decode`], also returning the EXIF orientation (1..=8) when present.
pub fn decode_with_orientation(ctx: &Ctx, bytes: &[u8]) -> Result<(DynamicImage, u8), String> {
    let kind = sniff(bytes);
    let Some(fmt) = kind.image_format() else {
        return Err(match kind {
            Kind::Svg => "this is an SVG; use the svg_* tools (svg_preview to rasterize)".into(),
            Kind::Unknown => "not a recognised image (png, jpeg, gif, webp, bmp, tiff)".into(),
            k => format!("{} is not decoded in-process; use image_convert to turn it into PNG first", k.name()),
        });
    };
    let mut reader = ImageReader::with_format(Cursor::new(bytes), fmt);
    let mut lim = image::Limits::default();
    lim.max_image_width = Some(ctx.limits.max_side);
    lim.max_image_height = Some(ctx.limits.max_side);
    lim.max_alloc = Some(ctx.limits.max_pixels.saturating_mul(4).min(1 << 31));
    reader.limits(lim);
    let mut dec = reader.into_decoder().map_err(|e| format!("cannot decode {}: {e}", kind.name()))?;
    let (w, h) = dec.dimensions();
    check_pixels(ctx, w, h)?;
    let orient = dec.orientation().map(orientation_code).unwrap_or(1);
    let img = DynamicImage::from_decoder(dec).map_err(|e| format!("cannot decode {}: {e}", kind.name()))?;
    Ok((img, orient))
}

fn orientation_code(o: image::metadata::Orientation) -> u8 {
    use image::metadata::Orientation::*;
    match o {
        NoTransforms => 1,
        FlipHorizontal => 2,
        Rotate180 => 3,
        FlipVertical => 4,
        Rotate90FlipH => 5,
        Rotate90 => 6,
        Rotate270FlipH => 7,
        Rotate270 => 8,
    }
}

pub fn apply_orientation(img: &mut DynamicImage, code: u8) {
    if let Some(o) = image::metadata::Orientation::from_exif(code) {
        img.apply_orientation(o);
    }
}

pub fn check_pixels(ctx: &Ctx, w: u32, h: u32) -> Result<(), String> {
    if w == 0 || h == 0 {
        return Err("image has no pixels".into());
    }
    if w > ctx.limits.max_side || h > ctx.limits.max_side || (w as u64) * (h as u64) > ctx.limits.max_pixels {
        return Err(format!(
            "image is {w}x{h}; the limit is {} px per side and {} MP",
            ctx.limits.max_side,
            ctx.limits.max_pixels / 1_000_000
        ));
    }
    Ok(())
}

/// Read and decode a project image.
pub fn open(ctx: &Ctx, rel: &str) -> Result<(String, Vec<u8>, DynamicImage), String> {
    let (norm, bytes) = ctx.read_input(rel)?;
    let img = decode(ctx, &bytes).map_err(|e| format!("{norm}: {e}"))?;
    Ok((norm, bytes, img))
}

/// Output formats the in-process encoders write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutFormat {
    Png,
    Jpeg,
    Webp,
    Bmp,
    Tiff,
    Gif,
}

impl OutFormat {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "png" => OutFormat::Png,
            "jpg" | "jpeg" => OutFormat::Jpeg,
            "webp" => OutFormat::Webp,
            "bmp" => OutFormat::Bmp,
            "tif" | "tiff" => OutFormat::Tiff,
            "gif" => OutFormat::Gif,
            _ => return None,
        })
    }

    /// From an explicit `format` argument, else the output extension.
    pub fn for_output(rel: &str, explicit: Option<&str>) -> Result<Self, String> {
        if let Some(f) = explicit {
            let fmt = Self::parse(f).ok_or_else(|| format!("unsupported format {f:?} (png, jpeg, webp, bmp, tiff, gif)"))?;
            let ext = std::path::Path::new(rel).extension().and_then(|e| e.to_str()).unwrap_or("");
            if Self::parse(ext).is_some_and(|e| e != fmt) {
                return Err(format!("output extension .{ext} does not match format {f}"));
            }
            return Ok(fmt);
        }
        let ext = std::path::Path::new(rel).extension().and_then(|e| e.to_str()).unwrap_or("");
        Self::parse(ext).ok_or_else(|| format!("output must end in .png, .jpg, .webp, .bmp, .tif or .gif (got {rel:?})"))
    }

    pub fn supports_alpha(self) -> bool {
        matches!(self, OutFormat::Png | OutFormat::Webp | OutFormat::Tiff | OutFormat::Gif)
    }
}

/// Encode with the in-process encoders. `quality` applies to JPEG (1-100).
pub fn encode(img: &DynamicImage, fmt: OutFormat, quality: u8) -> Result<Vec<u8>, String> {
    use image::codecs::{jpeg::JpegEncoder, png};
    let mut out = Vec::new();
    match fmt {
        OutFormat::Png => {
            let enc = png::PngEncoder::new_with_quality(&mut out, png::CompressionType::Best, png::FilterType::Adaptive);
            img.write_with_encoder(enc).map_err(|e| format!("png encode: {e}"))?;
        }
        OutFormat::Jpeg => {
            let rgb = DynamicImage::ImageRgb8(img.to_rgb8());
            let enc = JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100));
            rgb.write_with_encoder(enc).map_err(|e| format!("jpeg encode: {e}"))?;
        }
        OutFormat::Webp => {
            let rgba = DynamicImage::ImageRgba8(img.to_rgba8());
            rgba.write_to(&mut Cursor::new(&mut out), ImageFormat::WebP).map_err(|e| format!("webp encode: {e}"))?;
        }
        OutFormat::Bmp => {
            img.write_to(&mut Cursor::new(&mut out), ImageFormat::Bmp).map_err(|e| format!("bmp encode: {e}"))?;
        }
        OutFormat::Tiff => {
            img.write_to(&mut Cursor::new(&mut out), ImageFormat::Tiff).map_err(|e| format!("tiff encode: {e}"))?;
        }
        OutFormat::Gif => {
            let rgba = DynamicImage::ImageRgba8(img.to_rgba8());
            rgba.write_to(&mut Cursor::new(&mut out), ImageFormat::Gif).map_err(|e| format!("gif encode: {e}"))?;
        }
    }
    Ok(out)
}

pub fn png_bytes(img: &DynamicImage) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let enc = image::codecs::png::PngEncoder::new_with_quality(
        &mut out,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Adaptive,
    );
    img.write_with_encoder(enc).map_err(|e| format!("png encode: {e}"))?;
    Ok(out)
}

pub fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// A PNG preview no larger than `max_side`, and under `max_bytes` (shrinking
/// further when needed). Returns (base64, width, height).
pub fn preview_b64(img: &DynamicImage, max_side: u32, max_bytes: usize) -> Result<(String, u32, u32), String> {
    let mut side = max_side.max(16);
    loop {
        let p = fit_within(img, side);
        let png = png_bytes(&p)?;
        if png.len() * 4 / 3 <= max_bytes || side <= 32 {
            if png.len() * 4 / 3 > max_bytes {
                return Err("preview does not fit the inline size limit".into());
            }
            return Ok((b64(&png), p.width(), p.height()));
        }
        side = side * 3 / 4;
    }
}

/// Downscale (never upscale) so the longest side is at most `side`.
pub fn fit_within(img: &DynamicImage, side: u32) -> DynamicImage {
    if img.width() <= side && img.height() <= side {
        return img.clone();
    }
    img.resize(side, side, image::imageops::FilterType::Triangle)
}

/// Working copy for analysis: RGBA, longest side at most `side`.
pub fn analysis_copy(img: &DynamicImage, side: u32) -> RgbaImage {
    fit_within(img, side).to_rgba8()
}
