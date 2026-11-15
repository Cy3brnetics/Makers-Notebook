//! Write a barcode PNG (used by the end-to-end test): `barcode_png <datamatrix|qr|code128> <text> <out.png>`.
//! In the text, `<GS>`, `<RS>` and `<EOT>` stand for the control characters.
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [fmt, text, out] = a.as_slice() else {
        eprintln!("usage: barcode_png <datamatrix|qr|code128> <text> <out.png>");
        std::process::exit(2);
    };
    let t = text.replace("<GS>", "\u{1d}").replace("<RS>", "\u{1e}").replace("<EOT>", "\u{4}");
    let (px, w, h) = mn_inventory_io::barcode::render(&t, fmt, 6).expect("render");
    std::fs::write(out, mn_inventory_io::barcode::png(px, w, h).expect("png")).expect("write");
}
