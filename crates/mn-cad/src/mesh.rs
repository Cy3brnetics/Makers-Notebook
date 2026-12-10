//! Triangle meshes: STL (ASCII and binary), OBJ and 3MF readers, stats, and
//! a 3MF writer with metadata for slicer handoff.

use crate::{CadError, Result};
use serde::Serialize;
use std::io::{Read, Write};

#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct Mesh {
    /// Triangle soup: 9 floats (3 vertices) per triangle.
    #[serde(skip)]
    pub positions: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Stats {
    pub triangles: usize,
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub size: [f32; 3],
    /// Signed-volume sum; meaningful for closed meshes (mm³).
    pub volume: f64,
    pub area: f64,
}

impl Mesh {
    pub fn triangles(&self) -> usize {
        self.positions.len() / 9
    }

    pub fn stats(&self) -> Stats {
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for v in self.positions.as_chunks::<3>().0.iter() {
            for k in 0..3 {
                min[k] = min[k].min(v[k]);
                max[k] = max[k].max(v[k]);
            }
        }
        if self.positions.is_empty() {
            min = [0.0; 3];
            max = [0.0; 3];
        }
        let (mut volume, mut area) = (0.0f64, 0.0f64);
        for t in self.positions.as_chunks::<9>().0.iter() {
            let a = [t[0] as f64, t[1] as f64, t[2] as f64];
            let b = [t[3] as f64, t[4] as f64, t[5] as f64];
            let c = [t[6] as f64, t[7] as f64, t[8] as f64];
            volume += (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0])) / 6.0;
            let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let w = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let cr = [u[1] * w[2] - u[2] * w[1], u[2] * w[0] - u[0] * w[2], u[0] * w[1] - u[1] * w[0]];
            area += (cr[0] * cr[0] + cr[1] * cr[1] + cr[2] * cr[2]).sqrt() / 2.0;
        }
        Stats { triangles: self.triangles(), size: [max[0] - min[0], max[1] - min[1], max[2] - min[2]], min, max, volume: volume.abs(), area }
    }

    /// Little-endian f32 bytes, for transfer to the viewport.
    pub fn position_bytes(&self) -> Vec<u8> {
        self.positions.iter().flat_map(|f| f.to_le_bytes()).collect()
    }
}

pub fn parse_stl(bytes: &[u8]) -> Result<Mesh> {
    if bytes.len() >= 84 {
        let n = u32::from_le_bytes(bytes[80..84].try_into().expect("4 bytes")) as usize;
        if 84 + n * 50 == bytes.len() {
            let mut positions = Vec::with_capacity(n * 9);
            for i in 0..n {
                let t = &bytes[84 + i * 50 + 12..84 + i * 50 + 48];
                positions.extend(t.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)));
            }
            return Ok(Mesh { positions });
        }
    }
    let text = std::str::from_utf8(bytes).map_err(|_| CadError::Parse("not a valid STL (binary size mismatch, not ASCII)".into()))?;
    if !text.trim_start().starts_with("solid") {
        return Err(CadError::Parse("not an STL file".into()));
    }
    let mut positions = Vec::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        if it.next() == Some("vertex") {
            for _ in 0..3 {
                let v: f32 = it.next().and_then(|x| x.parse().ok()).ok_or_else(|| CadError::Parse(format!("bad vertex line: {line}")))?;
                positions.push(v);
            }
        }
    }
    if !positions.len().is_multiple_of(9) {
        return Err(CadError::Parse("STL vertex count is not a multiple of 3".into()));
    }
    Ok(Mesh { positions })
}

pub fn parse_obj(text: &str) -> Result<Mesh> {
    let mut verts: Vec<[f32; 3]> = Vec::new();
    let mut positions = Vec::new();
    for (ln, line) in text.lines().enumerate() {
        let mut it = line.split_whitespace();
        match it.next() {
            Some("v") => {
                let v: Vec<f32> = it.take(3).filter_map(|x| x.parse().ok()).collect();
                if v.len() != 3 {
                    return Err(CadError::Parse(format!("line {}: bad vertex", ln + 1)));
                }
                verts.push([v[0], v[1], v[2]]);
            }
            Some("f") => {
                let idx: Vec<usize> = it
                    .map(|t| {
                        let i: i64 = t.split('/').next().and_then(|x| x.parse().ok()).unwrap_or(0);
                        let n = verts.len() as i64;
                        let r = if i < 0 { n + i } else { i - 1 };
                        if (0..n).contains(&r) { Ok(r as usize) } else { Err(CadError::Parse(format!("line {}: face index {i} out of range", ln + 1))) }
                    })
                    .collect::<Result<_>>()?;
                // Fan triangulation for polygons.
                for k in 1..idx.len().saturating_sub(1) {
                    for &j in &[idx[0], idx[k], idx[k + 1]] {
                        positions.extend_from_slice(&verts[j]);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(Mesh { positions })
}

/// Largest uncompressed `.model` part accepted.
pub const MAX_3MF_MODEL: u64 = 512 << 20;

pub fn parse_3mf(bytes: &[u8]) -> Result<Mesh> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| CadError::Parse(format!("3MF: {e}")))?;
    let names: Vec<String> = (0..z.len()).filter_map(|i| z.by_index(i).ok().map(|f| f.name().to_string())).collect();
    let mut positions = Vec::new();
    for name in names.iter().filter(|n| n.to_lowercase().ends_with(".model")) {
        // Capped: a small 3MF can inflate to gigabytes (a zip bomb).
        let mut xml = String::new();
        let entry = z.by_name(name).map_err(|e| CadError::Parse(e.to_string()))?;
        entry.take(MAX_3MF_MODEL + 1).read_to_string(&mut xml)?;
        if xml.len() as u64 > MAX_3MF_MODEL {
            return Err(CadError::Parse(format!("3MF model {name} is larger than {} MiB uncompressed", MAX_3MF_MODEL >> 20)));
        }
        positions.extend(model_triangles(&xml)?);
    }
    if positions.is_empty() {
        return Err(CadError::Parse("3MF contains no mesh".into()));
    }
    Ok(Mesh { positions })
}

/// Triangles of every `<mesh>` in a 3MF model (build transforms ignored).
fn model_triangles(xml: &str) -> Result<Vec<f32>> {
    use quick_xml::events::Event;
    let mut r = quick_xml::Reader::from_str(xml);
    let mut verts: Vec<[f32; 3]> = Vec::new();
    let mut out = Vec::new();
    loop {
        match r.read_event().map_err(|e| CadError::Parse(format!("3MF XML: {e}")))? {
            Event::Start(e) | Event::Empty(e) => {
                let local = e.local_name();
                let attr = |k: &str| -> Option<String> {
                    e.attributes().flatten().find(|a| a.key.local_name().as_ref() == k).and_then(|a| a.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok().map(|v| v.into_owned()))
                };
                match local.as_ref() {
                    "mesh" => verts.clear(),
                    "vertex" => {
                        let p = |k| attr(k).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
                        verts.push([p("x"), p("y"), p("z")]);
                    }
                    "triangle" => {
                        for k in ["v1", "v2", "v3"] {
                            let i: usize = attr(k).and_then(|v| v.parse().ok()).ok_or_else(|| CadError::Parse("3MF triangle without index".into()))?;
                            let v = verts.get(i).ok_or_else(|| CadError::Parse(format!("3MF vertex index {i} out of range")))?;
                            out.extend_from_slice(v);
                        }
                    }
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(out)
}

pub fn parse_any(name: &str, bytes: &[u8]) -> Result<Mesh> {
    let n = name.to_lowercase();
    if n.ends_with(".stl") {
        parse_stl(bytes)
    } else if n.ends_with(".obj") {
        parse_obj(&String::from_utf8_lossy(bytes))
    } else if n.ends_with(".3mf") {
        parse_3mf(bytes)
    } else {
        Err(CadError::Parse(format!("unsupported mesh format: {name}")))
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// A 3MF package (core spec) with deduplicated vertices and `<metadata>`
/// entries (Title, Designer, Description, plus any extra keys such as
/// customizer parameters).
pub fn write_3mf(mesh: &Mesh, metadata: &[(String, String)]) -> Result<Vec<u8>> {
    use std::collections::HashMap;
    let mut index: HashMap<[u32; 3], usize> = HashMap::new();
    let mut verts: Vec<[f32; 3]> = Vec::new();
    let mut tris: Vec<[usize; 3]> = Vec::new();
    for t in mesh.positions.as_chunks::<9>().0.iter() {
        let mut ids = [0usize; 3];
        for (k, v) in t.as_chunks::<3>().0.iter().enumerate() {
            let key = [v[0].to_bits(), v[1].to_bits(), v[2].to_bits()];
            ids[k] = *index.entry(key).or_insert_with(|| {
                verts.push([v[0], v[1], v[2]]);
                verts.len() - 1
            });
        }
        if ids[0] != ids[1] && ids[1] != ids[2] && ids[0] != ids[2] {
            tris.push(ids);
        }
    }
    let mut model = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<model unit=\"millimeter\" xml:lang=\"en-US\" xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\">\n");
    for (k, v) in metadata {
        model.push_str(&format!("  <metadata name=\"{}\">{}</metadata>\n", esc(k), esc(v)));
    }
    model.push_str("  <resources>\n    <object id=\"1\" type=\"model\">\n      <mesh>\n        <vertices>\n");
    for v in &verts {
        model.push_str(&format!("          <vertex x=\"{}\" y=\"{}\" z=\"{}\"/>\n", v[0], v[1], v[2]));
    }
    model.push_str("        </vertices>\n        <triangles>\n");
    for t in &tris {
        model.push_str(&format!("          <triangle v1=\"{}\" v2=\"{}\" v3=\"{}\"/>\n", t[0], t[1], t[2]));
    }
    model.push_str("        </triangles>\n      </mesh>\n    </object>\n  </resources>\n  <build>\n    <item objectid=\"1\"/>\n  </build>\n</model>\n");
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let err = |e: zip::result::ZipError| CadError::Parse(e.to_string());
        z.start_file("[Content_Types].xml", o).map_err(err)?;
        z.write_all(br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>
"#)?;
        z.start_file("_rels/.rels", o).map_err(err)?;
        z.write_all(br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>
"#)?;
        z.start_file("3D/3dmodel.model", o).map_err(err)?;
        z.write_all(model.as_bytes())?;
        z.finish().map_err(err)?;
    }
    Ok(buf.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unit cube as 12 triangles, outward-facing.
    fn cube() -> Mesh {
        let v = |x: f32, y: f32, z: f32| [x, y, z];
        let c = [v(0., 0., 0.), v(1., 0., 0.), v(1., 1., 0.), v(0., 1., 0.), v(0., 0., 1.), v(1., 0., 1.), v(1., 1., 1.), v(0., 1., 1.)];
        let f = [[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7], [0, 1, 5], [0, 5, 4], [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7]];
        Mesh { positions: f.iter().flat_map(|t| t.iter().flat_map(|&i| c[i])).collect() }
    }

    fn binary_stl(m: &Mesh) -> Vec<u8> {
        let mut b = vec![0u8; 80];
        b.extend((m.triangles() as u32).to_le_bytes());
        for t in m.positions.as_chunks::<9>().0.iter() {
            b.extend([0u8; 12]);
            for f in t {
                b.extend(f.to_le_bytes());
            }
            b.extend([0u8; 2]);
        }
        b
    }

    #[test]
    fn cube_stats() {
        let s = cube().stats();
        assert_eq!(s.triangles, 12);
        assert_eq!(s.size, [1.0, 1.0, 1.0]);
        assert!((s.volume - 1.0).abs() < 1e-9, "{}", s.volume);
        assert!((s.area - 6.0).abs() < 1e-9);
    }

    #[test]
    fn stl_binary_and_ascii() {
        let m = cube();
        assert_eq!(parse_stl(&binary_stl(&m)).unwrap(), m);
        let ascii = "solid c\n facet normal 0 0 -1\n  outer loop\n   vertex 0 0 0\n   vertex 1 1 0\n   vertex 1 0 0\n  endloop\n endfacet\nendsolid c\n";
        assert_eq!(parse_stl(ascii.as_bytes()).unwrap().triangles(), 1);
        assert!(parse_stl(b"garbage").is_err());
    }

    #[test]
    fn obj_with_quads_and_negative_indices() {
        let m = parse_obj("v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf 1 2 3 4\nf -4/1/1 -3 -2\n").unwrap();
        assert_eq!(m.triangles(), 3);
        assert!(parse_obj("v 0 0 0\nf 1 2 3\n").is_err());
    }

    #[test]
    fn threemf_round_trip_with_metadata() {
        let m = cube();
        let bytes = write_3mf(&m, &[("Title".into(), "Case <v2>".into()), ("width".into(), "40".into())]).unwrap();
        let back = parse_3mf(&bytes).unwrap();
        assert_eq!(back.triangles(), 12);
        assert!((back.stats().volume - 1.0).abs() < 1e-6);
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
        let mut xml = String::new();
        z.by_name("3D/3dmodel.model").unwrap().read_to_string(&mut xml).unwrap();
        assert!(xml.contains("<metadata name=\"Title\">Case &lt;v2&gt;</metadata>"));
        assert_eq!(xml.matches("<vertex ").count(), 8, "vertices deduplicated");
    }
}
