//! Minimal, bounds-checked metadata readers (EXIF/TIFF IFDs, PNG chunks,
//! JPEG segments) and lossless metadata stripping for PNG and JPEG. Used
//! when exiftool is absent, and for privacy stripping without re-encoding.

use crate::load::Kind;
use serde_json::{json, Map, Value};

#[derive(Debug, Default, Clone)]
pub struct Meta {
    pub dpi: Option<(f64, f64)>,
    pub exif: Map<String, Value>,
    pub orientation: Option<u16>,
    pub gps_present: bool,
    pub gps: Option<(f64, f64)>,
    /// Free text found in metadata: (field, text).
    pub texts: Vec<(String, String)>,
    pub chunks: Vec<String>,
}

pub fn read(bytes: &[u8], kind: Kind) -> Meta {
    let mut m = Meta::default();
    match kind {
        Kind::Png => png_meta(bytes, &mut m),
        Kind::Jpeg => jpeg_meta(bytes, &mut m),
        Kind::Tiff => tiff(bytes, &mut m),
        Kind::Webp => webp_meta(bytes, &mut m),
        _ => {}
    }
    m
}

fn be32(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?))
}
fn be16(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(i..i + 2)?.try_into().ok()?))
}

fn png_meta(b: &[u8], m: &mut Meta) {
    let mut i = 8;
    let mut n = 0;
    while i + 8 <= b.len() && n < 4096 {
        n += 1;
        let Some(len) = be32(b, i) else { break };
        let len = len as usize;
        let ty = String::from_utf8_lossy(&b[i + 4..i + 8]).into_owned();
        let Some(data) = b.get(i + 8..i + 8 + len) else { break };
        match ty.as_str() {
            "pHYs" if len >= 9 && data[8] == 1 => {
                let x = be32(data, 0).unwrap_or(0) as f64 * 0.0254;
                let y = be32(data, 4).unwrap_or(0) as f64 * 0.0254;
                m.dpi = Some(((x * 10.0).round() / 10.0, (y * 10.0).round() / 10.0));
            }
            "tEXt" => {
                if let Some(z) = data.iter().position(|&c| c == 0) {
                    let k = latin1(&data[..z]);
                    m.texts.push((format!("png:{k}"), latin1(&data[z + 1..])));
                }
            }
            "iTXt" => {
                if let Some(z) = data.iter().position(|&c| c == 0) {
                    let k = latin1(&data[..z]);
                    let rest = &data[z + 1..];
                    if rest.len() >= 2 && rest[0] == 0 {
                        let rest = &rest[2..];
                        // language\0 translated\0 text
                        let mut parts = rest.splitn(3, |&c| c == 0);
                        let _ = parts.next();
                        let _ = parts.next();
                        if let Some(t) = parts.next() {
                            m.texts.push((format!("png:{k}"), String::from_utf8_lossy(t).into_owned()));
                        }
                    } else {
                        m.texts.push((format!("png:{k}"), "(compressed text not shown)".into()));
                    }
                }
            }
            "zTXt" => m.texts.push(("png:zTXt".into(), "(compressed text not shown)".into())),
            "eXIf" => tiff(data, m),
            _ => {}
        }
        if !matches!(ty.as_str(), "IHDR" | "IDAT" | "IEND" | "PLTE") && !m.chunks.contains(&ty) {
            m.chunks.push(ty.clone());
        }
        if ty == "IEND" {
            break;
        }
        i += 12 + len;
    }
}

fn latin1(b: &[u8]) -> String {
    b.iter().take(4096).map(|&c| c as char).collect()
}

fn jpeg_meta(b: &[u8], m: &mut Meta) {
    let mut i = 2;
    while i + 4 <= b.len() {
        if b[i] != 0xFF {
            break;
        }
        let marker = b[i + 1];
        if marker == 0xD8 || (0xD0..=0xD7).contains(&marker) || marker == 0x01 || marker == 0xFF {
            i += if marker == 0xFF { 1 } else { 2 };
            continue;
        }
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        let Some(len) = be16(b, i + 2) else { break };
        let len = len as usize;
        if len < 2 {
            break;
        }
        let Some(data) = b.get(i + 4..i + 2 + len) else { break };
        match marker {
            0xE0 if data.starts_with(b"JFIF\0") && data.len() >= 12 => {
                let unit = data[7];
                let x = be16(data, 8).unwrap_or(0) as f64;
                let y = be16(data, 10).unwrap_or(0) as f64;
                match unit {
                    1 => m.dpi = Some((x, y)),
                    2 => m.dpi = Some((x * 2.54, y * 2.54)),
                    _ => {}
                }
            }
            0xE1 if data.starts_with(b"Exif\0\0") => tiff(&data[6..], m),
            0xE1 if data.starts_with(b"http://ns.adobe.com/xap/1.0/\0") => {
                m.chunks.push("XMP".into());
                let x = String::from_utf8_lossy(&data[29..]);
                m.texts.push(("xmp".into(), x.chars().take(4096).collect()));
            }
            0xFE => m.texts.push(("jpeg:comment".into(), String::from_utf8_lossy(data).chars().take(4096).collect())),
            0xE2..=0xEF => {
                let tag = format!("APP{}", marker - 0xE0);
                if !m.chunks.contains(&tag) {
                    m.chunks.push(tag);
                }
            }
            _ => {}
        }
        i += 2 + len;
    }
}

fn webp_meta(b: &[u8], m: &mut Meta) {
    let mut i = 12;
    while i + 8 <= b.len() {
        let ty = &b[i..i + 4];
        let len = u32::from_le_bytes(b[i + 4..i + 8].try_into().unwrap_or([0; 4])) as usize;
        let Some(data) = b.get(i + 8..i + 8 + len) else { break };
        if ty == b"EXIF" {
            let d = data.strip_prefix(b"Exif\0\0").unwrap_or(data);
            tiff(d, m);
        } else if ty == b"XMP " {
            m.texts.push(("xmp".into(), String::from_utf8_lossy(data).chars().take(4096).collect()));
        }
        i += 8 + len + (len & 1);
    }
}

struct T<'a> {
    b: &'a [u8],
    le: bool,
}

impl T<'_> {
    fn u16(&self, i: usize) -> Option<u16> {
        let s: [u8; 2] = self.b.get(i..i + 2)?.try_into().ok()?;
        Some(if self.le { u16::from_le_bytes(s) } else { u16::from_be_bytes(s) })
    }
    fn u32(&self, i: usize) -> Option<u32> {
        let s: [u8; 4] = self.b.get(i..i + 4)?.try_into().ok()?;
        Some(if self.le { u32::from_le_bytes(s) } else { u32::from_be_bytes(s) })
    }
    /// (tag, type, count, value offset or inline position)
    fn entries(&self, ifd: usize) -> Vec<(u16, u16, u32, usize)> {
        let Some(n) = self.u16(ifd) else { return Vec::new() };
        let mut v = Vec::new();
        for k in 0..(n as usize).min(512) {
            let e = ifd + 2 + k * 12;
            let (Some(tag), Some(ty), Some(cnt)) = (self.u16(e), self.u16(e + 2), self.u32(e + 4)) else { break };
            let size = match ty {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 | 11 => 4,
                5 | 10 | 12 => 8,
                _ => continue,
            } * cnt as usize;
            let pos = if size <= 4 { e + 8 } else { self.u32(e + 8).unwrap_or(u32::MAX) as usize };
            if pos.checked_add(size).is_none_or(|end| end > self.b.len()) {
                continue;
            }
            v.push((tag, ty, cnt, pos));
        }
        v
    }
    fn ascii(&self, pos: usize, cnt: u32) -> String {
        let s = &self.b[pos..pos + (cnt as usize).min(4096)];
        let s = s.split(|&c| c == 0).next().unwrap_or(&[]);
        String::from_utf8_lossy(s).trim().to_string()
    }
    fn rational(&self, pos: usize) -> Option<f64> {
        let n = self.u32(pos)? as f64;
        let d = self.u32(pos + 4)? as f64;
        (d != 0.0).then(|| n / d)
    }
    fn short_or_long(&self, ty: u16, pos: usize) -> Option<u32> {
        match ty {
            3 => self.u16(pos).map(u32::from),
            4 => self.u32(pos),
            _ => None,
        }
    }
}

/// Parse a TIFF-structured EXIF block.
pub fn tiff(b: &[u8], m: &mut Meta) {
    let le = match b.get(0..2) {
        Some(b"II") => true,
        Some(b"MM") => false,
        _ => return,
    };
    let t = T { b, le };
    let Some(ifd0) = t.u32(4) else { return };
    let mut exif_ifd = None;
    let mut gps_ifd = None;
    let (mut xres, mut yres, mut unit) = (None, None, 2u32);
    for (tag, ty, cnt, pos) in t.entries(ifd0 as usize) {
        match tag {
            0x010F => put(m, "make", t.ascii(pos, cnt)),
            0x0110 => put(m, "model", t.ascii(pos, cnt)),
            0x0131 => put(m, "software", t.ascii(pos, cnt)),
            0x0132 => put(m, "modified", t.ascii(pos, cnt)),
            0x0112 => m.orientation = t.short_or_long(ty, pos).map(|v| v as u16),
            0x011A => xres = t.rational(pos),
            0x011B => yres = t.rational(pos),
            0x0128 => unit = t.short_or_long(ty, pos).unwrap_or(2),
            0x010E => m.texts.push(("exif:ImageDescription".into(), t.ascii(pos, cnt))),
            0x013B => m.texts.push(("exif:Artist".into(), t.ascii(pos, cnt))),
            0x8298 => m.texts.push(("exif:Copyright".into(), t.ascii(pos, cnt))),
            0x8769 => exif_ifd = t.short_or_long(ty, pos),
            0x8825 => gps_ifd = t.short_or_long(ty, pos),
            _ => {}
        }
    }
    if let (Some(x), Some(y)) = (xres, yres) {
        let f = if unit == 3 { 2.54 } else { 1.0 };
        if m.dpi.is_none() && x > 0.0 {
            m.dpi = Some((x * f, y * f));
        }
    }
    if let Some(off) = exif_ifd {
        for (tag, ty, cnt, pos) in t.entries(off as usize) {
            match tag {
                0x9003 => put(m, "taken", t.ascii(pos, cnt)),
                0xA434 => put(m, "lens", t.ascii(pos, cnt)),
                0x829A => {
                    if let Some(v) = t.rational(pos) {
                        let s = if v > 0.0 && v < 1.0 { format!("1/{:.0} s", 1.0 / v) } else { format!("{v} s") };
                        put(m, "exposure", s);
                    }
                }
                0x829D => {
                    if let Some(v) = t.rational(pos) {
                        put(m, "f_number", format!("f/{v:.1}"));
                    }
                }
                0x8827 => {
                    if let Some(v) = t.short_or_long(ty, pos) {
                        m.exif.insert("iso".into(), json!(v));
                    }
                }
                0x920A => {
                    if let Some(v) = t.rational(pos) {
                        put(m, "focal_length", format!("{v:.1} mm"));
                    }
                }
                0x9286 if cnt > 8 => {
                    let raw = &b[pos + 8..pos + (cnt as usize).min(4096)];
                    let s = String::from_utf8_lossy(raw).trim_matches(char::from(0)).trim().to_string();
                    if !s.is_empty() {
                        m.texts.push(("exif:UserComment".into(), s));
                    }
                }
                _ => {}
            }
        }
    }
    if let Some(off) = gps_ifd {
        let entries = t.entries(off as usize);
        m.gps_present = !entries.is_empty();
        let mut lat = None;
        let mut lon = None;
        let mut lat_ref = 'N';
        let mut lon_ref = 'E';
        for (tag, _, cnt, pos) in entries {
            match tag {
                1 => lat_ref = t.ascii(pos, cnt).chars().next().unwrap_or('N'),
                3 => lon_ref = t.ascii(pos, cnt).chars().next().unwrap_or('E'),
                2 if cnt == 3 => lat = dms(&t, pos),
                4 if cnt == 3 => lon = dms(&t, pos),
                _ => {}
            }
        }
        if let (Some(a), Some(o)) = (lat, lon) {
            let a = if lat_ref == 'S' { -a } else { a };
            let o = if lon_ref == 'W' { -o } else { o };
            m.gps = Some((a, o));
        }
    }
}

fn dms(t: &T, pos: usize) -> Option<f64> {
    Some(t.rational(pos)? + t.rational(pos + 8)? / 60.0 + t.rational(pos + 16)? / 3600.0)
}

fn put(m: &mut Meta, k: &str, v: String) {
    if !v.is_empty() {
        m.exif.insert(k.into(), Value::String(v.chars().take(200).collect()));
    }
}

// ---- lossless stripping ---------------------------------------------------

/// Drop ancillary text/time/EXIF chunks from a PNG (keeps pixels, colour
/// management chunks unless `keep_icc` is false). Returns (bytes, removed).
pub fn strip_png(b: &[u8], keep_icc: bool) -> Option<(Vec<u8>, Vec<String>)> {
    if !b.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let mut out = b[..8].to_vec();
    let mut removed = Vec::new();
    let mut i = 8;
    while i + 12 <= b.len() {
        let len = be32(b, i)? as usize;
        let end = i.checked_add(12 + len)?;
        let chunk = b.get(i..end)?;
        let ty = &chunk[4..8];
        let drop = matches!(ty, b"tEXt" | b"zTXt" | b"iTXt" | b"eXIf" | b"tIME") || (!keep_icc && ty == b"iCCP");
        if drop {
            removed.push(String::from_utf8_lossy(ty).into_owned());
        } else {
            out.extend_from_slice(chunk);
        }
        i = end;
        if ty == b"IEND" {
            break;
        }
    }
    Some((out, removed))
}

/// Drop APP1..APP15 (except APP14 Adobe, which affects colour) and COM
/// segments from a JPEG. Entropy-coded data is copied untouched.
pub fn strip_jpeg(b: &[u8], keep_icc: bool) -> Option<(Vec<u8>, Vec<String>)> {
    if !b.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut out = vec![0xFF, 0xD8];
    let mut removed = Vec::new();
    let mut i = 2;
    loop {
        if i + 4 > b.len() || b[i] != 0xFF {
            return None;
        }
        let marker = b[i + 1];
        if marker == 0xDA {
            out.extend_from_slice(&b[i..]);
            break;
        }
        let len = be16(b, i + 2)? as usize;
        let end = i.checked_add(2 + len)?;
        let seg = b.get(i..end)?;
        let is_icc = marker == 0xE2 && seg.get(4..16) == Some(b"ICC_PROFILE\0");
        let drop = (marker == 0xFE) || ((0xE1..=0xEF).contains(&marker) && marker != 0xEE && !(keep_icc && is_icc));
        if drop {
            removed.push(if marker == 0xFE { "COM".into() } else { format!("APP{}", marker - 0xE0) });
        } else {
            out.extend_from_slice(seg);
        }
        i = end;
    }
    Some((out, removed))
}
