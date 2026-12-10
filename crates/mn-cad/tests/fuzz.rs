//! Mutation fuzzing (see crates/mn-fuzz): the parsers must not panic,
//! hang or blow up on malformed input. `MN_FUZZ_ITERS` raises the count.

use mn_fuzz::Fuzz;


#[test]
fn fuzz_gcode() {
    let g = "; generated\nG21\nG90\nM104 S200\nG28\nG1 Z0.3 F3000\nG1 X10 Y10 E1.5 F1200\nG2 X20 Y20 I5 J5\nG3 X10 Y10 R5\nG91\nG1 X-5\nG92 E0\nM2\n";
    Fuzz::new("gcode").seed(g).dict(["G1 ", "G2 ", "G3 ", "X", "Y", "Z", "I", "J", "R", "E", "F", "1e308", "-1e308", "nan", "inf", "G91\n", "G20\n", "(", ")", ";", "N"]).run_str(|t| {
        let _ = mn_cad::gcode::parse(t);
    });
}

#[test]
fn fuzz_stl_obj() {
    let mut bin = vec![0u8; 80];
    bin.extend_from_slice(&2u32.to_le_bytes());
    for tri in 0..2u32 {
        bin.extend_from_slice(&[0u8; 12]);
        for v in 0..9u32 {
            bin.extend_from_slice(&((tri + v) as f32).to_le_bytes());
        }
        bin.extend_from_slice(&[0, 0]);
    }
    let ascii = b"solid t\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid t\n".to_vec();
    Fuzz::new("stl").seeds([bin, ascii]).dict([&b"\xff\xff\xff\xff"[..], b"\x00\x00\x00\x40", b"solid", b"vertex ", b"facet"]).run(|b| {
        let _ = mn_cad::mesh::parse_stl(b);
    });
    let obj = "v 0 0 0\nv 1 0 0\nv 0 1 0\nv 0 0 1\nf 1 2 3\nf 1/1/1 2/2/2 4/4/4\nf -1 -2 -3\n";
    Fuzz::new("obj").seed(obj).dict(["f ", "v ", "/", "-", "0", "4294967296", "-4294967296"]).run_str(|t| {
        let _ = mn_cad::mesh::parse_obj(t);
    });
}

#[test]
fn fuzz_openscad_symbols_and_box() {
    let scad = "include <lib.scad>\nuse <MCAD/gears.scad>\n// [Size]\nwidth = 40; // [10:100]\nmodule box(w=10, h=5) { cube([w, h, 2]); }\nfunction area(r) = PI * r * r;\nbox(width);\n/* comment */\n";
    Fuzz::new("scad_symbols").seed(scad).dict(["module ", "function ", "(", ")", "{", "}", "/*", "*/", "//", "\"", "include <", "use <"]).run_str(|t| {
        let _ = mn_cad::symbols::parse(t);
        let _ = mn_cad::boxlib::parse(t);
    });
}

fn threemf(model: &str) -> Vec<u8> {
    use std::io::Write;
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    z.start_file("[Content_Types].xml", o).unwrap();
    z.write_all(br#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#).unwrap();
    z.start_file("3D/3dmodel.model", o).unwrap();
    z.write_all(model.as_bytes()).unwrap();
    z.finish().unwrap().into_inner()
}

#[test]
fn fuzz_3mf() {
    let m = r#"<?xml version="1.0"?><model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources><object id="1" type="model"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="10" y="0" z="0"/><vertex x="0" y="10" z="0"/><vertex x="0" y="0" z="10"/></vertices><triangles><triangle v1="0" v2="1" v3="2"/><triangle v1="0" v2="1" v3="3"/></triangles></mesh></object></resources><build><item objectid="1"/></build></model>"#;
    // Fuzz both the XML (re-zipped) and the raw zip container.
    Fuzz::new("3mf_model").seed(m).dict(["<vertex ", "<triangle ", "v1=\"", "\"18446744073709551615\"", "x=\"nan\"", "<mesh>", "</mesh>", "&amp;", "&#x0;", "<!ENTITY a \"aaaa\">", "xmlns:a=\"x\" "]).run(|b| {
        let _ = mn_cad::mesh::parse_3mf(&threemf(&String::from_utf8_lossy(b)));
    });
    Fuzz::new("3mf_zip").seed(threemf(m)).dict([&b"PK\x03\x04"[..], b"PK\x01\x02", b"\xff\xff\xff\xff"]).run(|b| {
        let _ = mn_cad::mesh::parse_3mf(b);
    });
}
