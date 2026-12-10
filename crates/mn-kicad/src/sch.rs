//! `.kicad_sch` reader (KiCad 6–9). Symbol bodies are drawn from the file's
//! own `lib_symbols` cache.

use crate::model::*;
use crate::sexpr::{parse, Node};
use crate::Error;
use std::collections::HashMap;

/// (unit, shape) pairs of a library symbol, in symbol space (y up).
struct LibSym {
    shapes: Vec<(i64, Prim)>,
}

fn lib_prims(sym: &Node, out: &mut Vec<(i64, Prim)>, unit: i64) {
    for c in sym.list() {
        match c.head() {
            Some("symbol") => {
                // Sub-symbols are named "<name>_<unit>_<style>"; style 2 is De Morgan.
                let name = c.str_at(1).unwrap_or("");
                let mut parts = name.rsplit('_');
                let style: i64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                let u: i64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                if style <= 1 {
                    lib_prims(c, out, u);
                }
            }
            Some("rectangle") => {
                if let (Some(a), Some(b)) = (pt(c, "start"), pt(c, "end")) {
                    out.push((unit, Prim::Poly { pts: vec![a, (b.0, a.1), b, (a.0, b.1)], closed: true, fill: false, w: width_of(c, 0.15) }));
                }
            }
            Some("polyline") => out.push((unit, Prim::Poly { pts: pts(c), closed: false, fill: false, w: width_of(c, 0.15) })),
            Some("circle") => {
                if let (Some(ce), Some(r)) = (pt(c, "center"), c.find("radius").and_then(|r| r.num_at(1))) {
                    out.push((unit, Prim::Circle { c: ce, r, w: width_of(c, 0.15), fill: false }));
                }
            }
            Some("arc") => {
                if let (Some(a), Some(m), Some(b)) = (pt(c, "start"), pt(c, "mid"), pt(c, "end")) {
                    out.push((unit, Prim::Arc { a, m, b, w: width_of(c, 0.15) }));
                }
            }
            Some("pin") => {
                if let (Some(at), Some(len)) = (c.find("at"), c.find("length").and_then(|l| l.num_at(1))) {
                    let (x, y, a) = (at.num_at(1).unwrap_or(0.0), at.num_at(2).unwrap_or(0.0), at.num_at(3).unwrap_or(0.0).to_radians());
                    out.push((unit, Prim::Line { a: (x, y), b: (x + len * a.cos(), y + len * a.sin()), w: 0.15 }));
                }
            }
            _ => {}
        }
    }
}

fn instance_reference<'a>(symbol: &'a Node, project: &str, path: &str, legacy: &HashMap<&str, &'a str>) -> Option<&'a str> {
    if let Some(instances) = symbol.find("instances") {
        let mut fallback = None;
        for entry in instances.find_all("project") {
            let reference = entry.find_all("path")
                .find(|p| p.str_at(1) == Some(path))
                .and_then(|p| p.find("reference"))
                .and_then(|r| r.str_at(1));
            if let Some(reference) = reference {
                if entry.str_at(1) == Some(project) { return Some(reference); }
                fallback.get_or_insert(reference);
            }
        }
        if fallback.is_some() { return fallback; }
    }
    // KiCad 6 stores symbol paths in the root file, without the root sheet UUID.
    let relative = path.trim_start_matches('/').split_once('/').map_or("", |(_, tail)| tail);
    let uuid = symbol.find("uuid")?.str_at(1)?;
    let key = if relative.is_empty() { format!("/{uuid}") } else { format!("/{relative}/{uuid}") };
    legacy.get(key.as_str()).copied()
}

fn symbol(n: &Node, libs: &HashMap<String, LibSym>, reference: Option<&str>) -> Option<Item> {
    let lib_id = n.find("lib_id")?.str_at(1)?.to_string();
    let at = n.find("at")?;
    let (ax, ay, rot) = (at.num_at(1)?, at.num_at(2)?, at.num_at(3).unwrap_or(0.0));
    let unit = n.find("unit").and_then(|u| u.num_at(1)).unwrap_or(1.0) as i64;
    let mirror = n.find("mirror").and_then(|m| m.str_at(1)).unwrap_or("");
    let mut it = Item::new(Kind::Symbol);
    it.lib = lib_id.clone();
    it.at = (ax, ay);
    it.rot = rot;
    it.layer = "Symbol".into();
    it.uuid = n.find("uuid").and_then(|u| u.str_at(1)).unwrap_or("").to_string();
    for p in n.find_all("property") {
        match p.str_at(1) {
            Some("Reference") => it.key = reference.or_else(|| p.str_at(2)).unwrap_or("").to_string(),
            Some("Value") => it.value = p.str_at(2).unwrap_or("").to_string(),
            Some(k) => {
                it.props.insert(k.to_string(), p.str_at(2).unwrap_or("").to_string());
            }
            None => {}
        }
    }
    // BOM flags (KiCad 6+): (in_bom no), (dnp yes). Stored under "~" keys,
    // which KiCad property names can't start with in practice.
    if n.find("in_bom").and_then(|x| x.str_at(1)) == Some("no") {
        it.props.insert("~in_bom".into(), "no".into());
    }
    if n.find("dnp").and_then(|x| x.str_at(1)) == Some("yes") {
        it.props.insert("~dnp".into(), "yes".into());
    }
    // Multi-unit parts share a reference: key by unit too.
    if unit > 1 && !it.key.is_empty() {
        it.key = format!("{}:{unit}", it.key);
    }
    let (s, c) = rot.to_radians().sin_cos();
    let tf = move |p: P| -> P {
        let (mut x, mut y) = p;
        if mirror == "x" {
            y = -y;
        }
        if mirror == "y" {
            x = -x;
        }
        let (rx, ry) = (x * c - y * s, x * s + y * c);
        (ax + rx, ay - ry)
    };
    let lib = n.find("lib_name").and_then(|l| l.str_at(1)).and_then(|l| libs.get(l)).or_else(|| libs.get(&lib_id));
    if let Some(l) = lib {
        for (u, prim) in &l.shapes {
            if *u == 0 || *u == unit {
                it.shapes.push(Shape { layer: "Symbol".into(), prim: map_prim(prim, &tf) });
            }
        }
    }
    if it.shapes.is_empty() {
        let pts: Vec<P> = [(-1.27, -1.27), (1.27, -1.27), (1.27, 1.27), (-1.27, 1.27)].into_iter().map(tf).collect();
        it.shapes.push(Shape { layer: "Symbol".into(), prim: Prim::Poly { pts, closed: true, fill: false, w: 0.15 } });
    }
    Some(it)
}

fn map_prim(p: &Prim, tf: &dyn Fn(P) -> P) -> Prim {
    match p {
        Prim::Line { a, b, w } => Prim::Line { a: tf(*a), b: tf(*b), w: *w },
        Prim::Arc { a, m, b, w } => Prim::Arc { a: tf(*a), m: tf(*m), b: tf(*b), w: *w },
        Prim::Circle { c, r, w, fill } => Prim::Circle { c: tf(*c), r: *r, w: *w, fill: *fill },
        Prim::Poly { pts, closed, fill, w } => Prim::Poly { pts: pts.iter().map(|p| tf(*p)).collect(), closed: *closed, fill: *fill, w: *w },
        Prim::BoardText { .. } => p.clone(),
        Prim::Text { p, s, size } => Prim::Text { p: tf(*p), s: s.clone(), size: *size },
    }
}

fn uuid_of(n: &Node) -> String {
    n.find("uuid").and_then(|u| u.str_at(1)).unwrap_or("").to_string()
}

pub fn parse_sch(src: &str) -> Result<Doc, Error> {
    let root = parse(src)?;
    parse_sheet(&root, None, None, "")
}

pub(crate) fn parse_sheet(root: &Node, instance: Option<&str>, legacy: Option<&Node>, project: &str) -> Result<Doc, Error> {
    if root.head() != Some("kicad_sch") {
        return Err(Error::NotKicad("schematic"));
    }
    let mut libs: HashMap<String, LibSym> = HashMap::new();
    if let Some(ls) = root.find("lib_symbols") {
        for s in ls.find_all("symbol") {
            let mut shapes = Vec::new();
            lib_prims(s, &mut shapes, 0);
            libs.insert(s.str_at(1).unwrap_or("").to_string(), LibSym { shapes });
        }
    }
    let legacy_refs = legacy.into_iter().flat_map(|table| table.find_all("path"))
        .filter_map(|entry| Some((entry.str_at(1)?, entry.find("reference")?.str_at(1)?)))
        .collect();
    let mut items = Vec::new();
    for n in root.list() {
        match n.head() {
            Some("symbol") => {
                let reference = instance.and_then(|path| instance_reference(n, project, path, &legacy_refs));
                items.extend(symbol(n, &libs, reference));
            }
            Some(h @ ("wire" | "bus")) => {
                let p = pts(n);
                if p.len() >= 2 {
                    let mut it = Item::new(if h == "wire" { Kind::Wire } else { Kind::Bus });
                    it.layer = if h == "wire" { "Wire" } else { "Bus" }.into();
                    it.uuid = uuid_of(n);
                    it.shapes.push(Shape { layer: it.layer.clone(), prim: Prim::Line { a: p[0], b: p[1], w: if h == "wire" { 0.15 } else { 0.35 } } });
                    items.push(it);
                }
            }
            Some("junction") => {
                if let Some(c) = pt(n, "at") {
                    let mut it = Item::new(Kind::Junction);
                    it.layer = "Wire".into();
                    it.uuid = uuid_of(n);
                    it.shapes.push(Shape { layer: "Wire".into(), prim: Prim::Circle { c, r: 0.45, w: 0.0, fill: true } });
                    items.push(it);
                }
            }
            Some("no_connect") => {
                if let Some(c) = pt(n, "at") {
                    let mut it = Item::new(Kind::NoConnect);
                    it.layer = "Wire".into();
                    it.uuid = uuid_of(n);
                    let d = 0.6;
                    for (a, b) in [((-d, -d), (d, d)), ((-d, d), (d, -d))] {
                        it.shapes.push(Shape { layer: "Wire".into(), prim: Prim::Line { a: (c.0 + a.0, c.1 + a.1), b: (c.0 + b.0, c.1 + b.1), w: 0.15 } });
                    }
                    items.push(it);
                }
            }
            Some("label" | "global_label" | "hierarchical_label") => {
                if let Some(p) = pt(n, "at") {
                    let mut it = Item::new(Kind::Label);
                    it.layer = "Label".into();
                    it.uuid = uuid_of(n);
                    it.at = p;
                    it.value = n.str_at(1).unwrap_or("").to_string();
                    it.lib = n.head().unwrap_or("").to_string();
                    it.shapes.push(Shape { layer: "Label".into(), prim: Prim::Circle { c: p, r: 0.3, w: 0.0, fill: true } });
                    it.shapes.push(Shape { layer: "Label".into(), prim: Prim::Text { p: (p.0 + 0.6, p.1 - 0.3), s: it.value.clone(), size: 1.27 } });
                    items.push(it);
                }
            }
            Some("sheet") => {
                if let (Some(a), Some(sz)) = (pt(n, "at"), n.find("size").and_then(xy)) {
                    let mut it = Item::new(Kind::Sheet);
                    it.layer = "Sheet".into();
                    it.uuid = uuid_of(n);
                    it.at = a;
                    for p in n.find_all("property") {
                        match p.str_at(1) {
                            Some("Sheetname" | "Sheet name") => it.key = p.str_at(2).unwrap_or("").to_string(),
                            Some("Sheetfile" | "Sheet file") => it.value = p.str_at(2).unwrap_or("").to_string(),
                            _ => {}
                        }
                    }
                    let b = (a.0 + sz.0, a.1 + sz.1);
                    it.shapes.push(Shape { layer: "Sheet".into(), prim: Prim::Poly { pts: vec![a, (b.0, a.1), b, (a.0, b.1)], closed: true, fill: false, w: 0.2 } });
                    it.shapes.push(Shape { layer: "Sheet".into(), prim: Prim::Text { p: (a.0 + 0.5, a.1 + 1.5), s: it.key.clone(), size: 1.27 } });
                    items.push(it);
                }
            }
            _ => {}
        }
    }
    Ok(Doc::new(DocKind::Sch, items))
}
