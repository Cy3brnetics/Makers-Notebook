//! Tiny raster drawing: thick lines, rectangles, circles, arrows and a
//! built-in 5x7 bitmap font (no font files, no text shaping).

use image::{Rgba, RgbaImage};

/// Hard-coded annotation colours (bright, readable on photos).
pub fn named_colour(name: &str) -> Option<Rgba<u8>> {
    Some(Rgba(match name {
        "red" => [235, 30, 35, 255],
        "green" => [20, 200, 60, 255],
        "blue" => [30, 110, 255, 255],
        "yellow" => [255, 225, 0, 255],
        "orange" => [255, 140, 0, 255],
        "magenta" => [240, 40, 220, 255],
        "cyan" => [0, 220, 235, 255],
        "white" => [255, 255, 255, 255],
        "black" => [0, 0, 0, 255],
        _ => return None,
    }))
}

pub const COLOURS: &[&str] = &["red", "green", "blue", "yellow", "orange", "magenta", "cyan", "white", "black"];

pub fn blend(img: &mut RgbaImage, x: i64, y: i64, c: Rgba<u8>) {
    if x < 0 || y < 0 || x >= img.width() as i64 || y >= img.height() as i64 {
        return;
    }
    let p = img.get_pixel_mut(x as u32, y as u32);
    let a = c.0[3] as u32;
    if a == 255 {
        *p = c;
        return;
    }
    for i in 0..3 {
        p.0[i] = ((c.0[i] as u32 * a + p.0[i] as u32 * (255 - a)) / 255) as u8;
    }
    p.0[3] = p.0[3].max(c.0[3]);
}

pub fn fill_rect(img: &mut RgbaImage, x0: i64, y0: i64, x1: i64, y1: i64, c: Rgba<u8>) {
    let (x0, x1) = (x0.min(x1).max(0), x0.max(x1).min(img.width() as i64 - 1));
    let (y0, y1) = (y0.min(y1).max(0), y0.max(y1).min(img.height() as i64 - 1));
    for y in y0..=y1 {
        for x in x0..=x1 {
            blend(img, x, y, c);
        }
    }
}

fn disc(img: &mut RgbaImage, cx: f64, cy: f64, r: f64, c: Rgba<u8>) {
    let r = r.max(0.5);
    let (x0, x1) = ((cx - r).floor() as i64, (cx + r).ceil() as i64);
    let (y0, y1) = ((cy - r).floor() as i64, (cy + r).ceil() as i64);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let dx = x as f64 - cx;
            let dy = y as f64 - cy;
            if dx * dx + dy * dy <= r * r {
                blend(img, x, y, c);
            }
        }
    }
}

/// A line `w` pixels wide (opaque colours only; stamping would double-blend).
pub fn line(img: &mut RgbaImage, a: (f64, f64), b: (f64, f64), w: f64, c: Rgba<u8>) {
    let len = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
    let steps = (len * 2.0).ceil().max(1.0) as usize;
    let r = (w / 2.0).max(0.5);
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        let x = a.0 + (b.0 - a.0) * t;
        let y = a.1 + (b.1 - a.1) * t;
        if r <= 0.75 {
            blend(img, x.round() as i64, y.round() as i64, c);
        } else {
            disc(img, x, y, r, c);
        }
    }
}

pub fn rect(img: &mut RgbaImage, x: f64, y: f64, w: f64, h: f64, lw: f64, c: Rgba<u8>) {
    line(img, (x, y), (x + w, y), lw, c);
    line(img, (x + w, y), (x + w, y + h), lw, c);
    line(img, (x + w, y + h), (x, y + h), lw, c);
    line(img, (x, y + h), (x, y), lw, c);
}

pub fn circle(img: &mut RgbaImage, cx: f64, cy: f64, r: f64, lw: f64, c: Rgba<u8>) {
    let half = lw / 2.0;
    let (x0, x1) = ((cx - r - half).floor() as i64, (cx + r + half).ceil() as i64);
    let (y0, y1) = ((cy - r - half).floor() as i64, (cy + r + half).ceil() as i64);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let d = ((x as f64 - cx).powi(2) + (y as f64 - cy).powi(2)).sqrt();
            if (d - r).abs() <= half.max(0.5) {
                blend(img, x, y, c);
            }
        }
    }
}

pub fn arrow(img: &mut RgbaImage, from: (f64, f64), to: (f64, f64), lw: f64, c: Rgba<u8>) {
    line(img, from, to, lw, c);
    let ang = (to.1 - from.1).atan2(to.0 - from.0);
    let head = (lw * 4.0).max(10.0);
    for s in [-0.5f64, 0.5] {
        let a = ang + std::f64::consts::PI + s;
        line(img, to, (to.0 + head * a.cos(), to.1 + head * a.sin()), lw, c);
    }
}

fn glyph(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        ' ' => [0; 7],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        'A' => [0x0E, 0x11, 0x11, 0x11, 0x1F, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x11, 0x19, 0x15, 0x13, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x15, 0x0A],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x11, 0x0A, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '.' => [0, 0, 0, 0, 0, 0x0C, 0x0C],
        ',' => [0, 0, 0, 0, 0x0C, 0x04, 0x08],
        ':' => [0, 0x0C, 0x0C, 0, 0x0C, 0x0C, 0],
        ';' => [0, 0x0C, 0x0C, 0, 0x0C, 0x04, 0x08],
        '-' => [0, 0, 0, 0x1F, 0, 0, 0],
        '_' => [0, 0, 0, 0, 0, 0, 0x1F],
        '/' => [0, 0x01, 0x02, 0x04, 0x08, 0x10, 0],
        '\\' => [0, 0x10, 0x08, 0x04, 0x02, 0x01, 0],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        '+' => [0, 0x04, 0x04, 0x1F, 0x04, 0x04, 0],
        '=' => [0, 0, 0x1F, 0, 0x1F, 0, 0],
        '#' => [0x0A, 0x0A, 0x1F, 0x0A, 0x1F, 0x0A, 0x0A],
        '%' => [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0, 0x04],
        '?' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0, 0x04],
        '\'' => [0x04, 0x04, 0x08, 0, 0, 0, 0],
        '"' => [0x0A, 0x0A, 0, 0, 0, 0, 0],
        '<' => [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02],
        '>' => [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08],
        '*' => [0, 0x04, 0x15, 0x0E, 0x15, 0x04, 0],
        '&' => [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D],
        '@' => [0x0E, 0x11, 0x17, 0x15, 0x17, 0x10, 0x0E],
        '°' => [0x0C, 0x12, 0x12, 0x0C, 0, 0, 0],
        'µ' | 'Μ' => [0, 0x11, 0x11, 0x11, 0x13, 0x1D, 0x10],
        'Ω' => [0x0E, 0x11, 0x11, 0x11, 0x0A, 0x0A, 0x1B],
        _ => [0x1F, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1F],
    }
}

/// Pixel size of `text` at `scale` (glyph 5x7, 1 px spacing).
pub fn text_size(text: &str, scale: u32) -> (u32, u32) {
    let n = text.chars().count() as u32;
    ((n * 6).saturating_sub(1) * scale, 7 * scale)
}

pub fn text(img: &mut RgbaImage, x: i64, y: i64, s: &str, scale: u32, c: Rgba<u8>) {
    let sc = scale.max(1) as i64;
    for (i, ch) in s.chars().enumerate() {
        let g = glyph(ch);
        let ox = x + i as i64 * 6 * sc;
        for (row, bits) in g.iter().enumerate() {
            for col in 0..5 {
                if bits & (0x10 >> col) != 0 {
                    fill_rect(img, ox + col * sc, y + row as i64 * sc, ox + col * sc + sc - 1, y + row as i64 * sc + sc - 1, c);
                }
            }
        }
    }
}

/// Text on a solid box (readable on any background).
pub fn label(img: &mut RgbaImage, x: i64, y: i64, s: &str, scale: u32, fg: Rgba<u8>, bg: Rgba<u8>) {
    let (w, h) = text_size(s, scale);
    let pad = scale.max(1) as i64 * 2;
    fill_rect(img, x, y, x + w as i64 + 2 * pad - 1, y + h as i64 + 2 * pad - 1, bg);
    text(img, x + pad, y + pad, s, scale, fg);
}

/// A contrasting text colour for a background.
pub fn contrast_for(bg: Rgba<u8>) -> Rgba<u8> {
    let l = 0.299 * bg.0[0] as f64 + 0.587 * bg.0[1] as f64 + 0.114 * bg.0[2] as f64;
    if l > 140.0 {
        Rgba([0, 0, 0, 255])
    } else {
        Rgba([255, 255, 255, 255])
    }
}
