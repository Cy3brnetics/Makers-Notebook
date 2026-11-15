//! Barcode images (§3.15.4): decode DataMatrix (DigiKey, Mouser), QR (LCSC)
//! and 1D codes from a photo or a webcam frame with `rxing` (a Rust port of
//! ZXing). The decoded text goes through the same parser as a USB scanner's
//! keystrokes (`mn_inventory::ingest::parse_barcode`).

use rxing::{BarcodeFormat, DecodeHints};

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Decoded {
    pub format: String,
    pub text: String,
}

/// Largest image accepted (pixels), so a huge photo cannot exhaust memory.
pub const MAX_PIXELS: u64 = 40_000_000;

/// Decode every barcode found in a PNG or JPEG.
pub fn decode_image(bytes: &[u8]) -> Result<Vec<Decoded>, String> {
    let img = image::load_from_memory(bytes).map_err(|e| format!("not a PNG or JPEG image: {e}"))?;
    if u64::from(img.width()) * u64::from(img.height()) > MAX_PIXELS {
        return Err("the image is too large (over 40 megapixels)".into());
    }
    let luma = img.to_luma8();
    let (w, h) = luma.dimensions();
    decode_luma(luma.into_raw(), w, h)
}

/// Decode from 8-bit grayscale pixels (row-major).
pub fn decode_luma(luma: Vec<u8>, width: u32, height: u32) -> Result<Vec<Decoded>, String> {
    if luma.len() as u64 != u64::from(width) * u64::from(height) {
        return Err("pixel buffer does not match the size".into());
    }
    let mut hints = DecodeHints { TryHarder: Some(true), ..Default::default() };
    let found = rxing::helpers::detect_multiple_in_luma_with_hints(luma.clone(), width, height, &mut hints).unwrap_or_default();
    let mut out: Vec<Decoded> = found.iter().map(|r| Decoded { format: format_name(r.getBarcodeFormat()), text: r.getText().to_string() }).collect();
    if out.is_empty() {
        // The multi-reader misses some small DataMatrix codes; try the single-code path too.
        if let Ok(r) = rxing::helpers::detect_in_luma_with_hints(luma, width, height, None, &mut hints) {
            out.push(Decoded { format: format_name(r.getBarcodeFormat()), text: r.getText().to_string() });
        }
    }
    out.dedup();
    if out.is_empty() {
        return Err("no barcode found in the image (try a sharper, closer photo with even light)".into());
    }
    Ok(out)
}

fn format_name(f: &BarcodeFormat) -> String {
    match f {
        BarcodeFormat::DATA_MATRIX => "DataMatrix".into(),
        BarcodeFormat::QR_CODE => "QR".into(),
        BarcodeFormat::CODE_128 => "Code 128".into(),
        BarcodeFormat::CODE_39 => "Code 39".into(),
        BarcodeFormat::EAN_13 => "EAN-13".into(),
        BarcodeFormat::UPC_A => "UPC-A".into(),
        BarcodeFormat::PDF_417 => "PDF417".into(),
        other => format!("{other:?}"),
    }
}

/// Render `text` as a barcode image (grayscale, `scale` pixels per module,
/// 4-module quiet zone). Used by tests and the e2e fixture generator.
pub fn render(text: &str, format: &str, scale: u32) -> Result<(Vec<u8>, u32, u32), String> {
    use rxing::Writer;
    let f = match format {
        "datamatrix" => BarcodeFormat::DATA_MATRIX,
        "qr" => BarcodeFormat::QR_CODE,
        "code128" => BarcodeFormat::CODE_128,
        _ => return Err(format!("unknown format {format}")),
    };
    let m = rxing::MultiFormatWriter.encode(text, &f, 0, 0).map_err(|e| e.to_string())?;
    let (mw, mh) = (m.getWidth(), m.getHeight());
    let q = 4;
    let (w, h) = ((mw + 2 * q) * scale, (mh + 2 * q) * scale);
    let mut px = vec![255u8; (w * h) as usize];
    for y in 0..mh {
        for x in 0..mw {
            if m.get(x, y) {
                for dy in 0..scale {
                    for dx in 0..scale {
                        px[(((y + q) * scale + dy) * w + (x + q) * scale + dx) as usize] = 0;
                    }
                }
            }
        }
    }
    Ok((px, w, h))
}

/// PNG bytes for [`render`]'s output.
pub fn png(px: Vec<u8>, w: u32, h: u32) -> Result<Vec<u8>, String> {
    let img = image::GrayImage::from_raw(w, h, px).ok_or("bad pixel buffer")?;
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_distributor_codes() {
        // A DigiKey-style ISO/IEC 15434 DataMatrix: fields separated by GS (0x1D), header with RS (0x1E).
        let dk = "[)>\u{1e}06\u{1d}PRMCF0603FT10K0CT-ND\u{1d}1PRMCF0603FT10K0\u{1d}Q100\u{1d}K12345\u{1e}\u{4}";
        let (px, w, h) = render(dk, "datamatrix", 6).unwrap();
        let png_bytes = png(px, w, h).unwrap();
        let got = decode_image(&png_bytes).unwrap();
        assert_eq!(got[0].format, "DataMatrix");
        assert_eq!(got[0].text, dk);
        let scan = mn_inventory::ingest::parse_barcode(&got[0].text).expect("the scanner parser reads the decoded text");
        assert_eq!(scan.quantity, 100.0);

        let lcsc = "{pbn:PICK2311010001,on:SO2311010001,pc:C25804,pm:0603WAF1002T5E,qty:200}";
        let (px, w, h) = render(lcsc, "qr", 5).unwrap();
        let got = decode_luma(px, w, h).unwrap();
        assert_eq!((got[0].format.as_str(), got[0].text.as_str()), ("QR", lcsc));
    }

    #[test]
    fn reports_images_without_codes() {
        let blank = vec![255u8; 100 * 100];
        assert!(decode_luma(blank, 100, 100).unwrap_err().contains("no barcode"));
        assert!(decode_image(b"not an image").is_err());
        assert!(decode_luma(vec![0; 10], 5, 5).is_err());
    }
}
