//! `.kicad_pcb` reader (KiCad 6–9 syntax; the v5 `module` keyword is accepted).

use crate::model::*;
use crate::sexpr::{parse, Node};
use crate::Error;

fn layer_of(n: &Node) -> String {
    n.find("layer").and_then(|l| l.str_at(1)).unwrap_or("").to_string()
}

fn uuid_of(n: &Node) -> String {
    n.find("uuid").or_else(|| n.find("tstamp")).and_then(|u| u.str_at(1)).unwrap_or("").to_string()
}

fn board_text(n: &Node, tf: &dyn Fn(P) -> P) -> Option<Shape> {
    let effects = n.find("effects");
    let hidden = |node: &Node| node.list().iter().any(|v| v.as_str() == Some("hide"))
        || node.find("hide").is_some_and(|v| v.str_at(1) != Some("no"));
    if hidden(n) || effects.is_some_and(hidden) { return None; }
    let at = n.find("at")?;
    let index = if n.head() == Some("gr_text") { 1 } else { 2 };
    let justify = effects.and_then(|e| e.find("justify"));
    let has = |value| justify.is_some_and(|j| j.list().iter().any(|v| v.as_str() == Some(value)));
    Some(Shape { layer: layer_of(n), prim: Prim::BoardText {
        p: tf(xy(at)?), s: n.str_at(index)?.into(), angle: at.num_at(3).unwrap_or(0.0),
        size: effects.and_then(|e| e.find("font")).and_then(|f| f.find("size")).and_then(|s| s.num_at(2)).unwrap_or(1.0),
        align: if has("left") { -1 } else if has("right") { 1 } else { 0 }, mirror: has("mirror"),
    } })
}

fn dimension(n: &Node) -> Item {
    let mut it = Item::new(Kind::Graphic);
    it.layer = layer_of(n);
    it.uuid = uuid_of(n);
    let style = n.find("style");
    let w = style.and_then(|s| s.find("thickness")).and_then(|v| v.num_at(1)).unwrap_or_else(|| width_of(n, 0.15));
    let mut line = |a, b| it.shapes.push(Shape { layer: it.layer.clone(), prim: Prim::Line { a, b, w } });
    for field in n.list() {
        if matches!(field.head(), Some("feature1" | "feature2" | "crossbar" | "arrow1a" | "arrow1b" | "arrow2a" | "arrow2b")) {
            if let [a,b] = pts(field)[..] { line(a,b); }
        }
    }
    if let [a,b] = pts(n)[..] {
        let kind = n.find("type").and_then(|v| v.str_at(1));
        if matches!(kind, Some("aligned" | "orthogonal")) {
            let height = n.find("height").and_then(|v| v.num_at(1)).unwrap_or_default();
            let length = dist(a,b);
            let (c,d) = if kind == Some("orthogonal") {
                if n.find("orientation").and_then(|v| v.num_at(1)) == Some(1.0) {
                    ((a.0+height,a.1),(a.0+height,b.1))
                } else { ((a.0,a.1+height),(b.0,a.1+height)) }
            } else if length > 0.0 {
                let offset = ((a.1-b.1)*height/length,(b.0-a.0)*height/length);
                ((a.0+offset.0,a.1+offset.1),(b.0+offset.0,b.1+offset.1))
            } else { (a,b) };
            line(a,c);
            line(b,d);
            line(c,d);
            let span = dist(c, d);
            if span > 0.0 {
                let arrow = style.and_then(|s| s.find("arrow_length")).and_then(|v| v.num_at(1)).unwrap_or(1.27);
                for (tip, other) in [(c,d), (d,c)] {
                    let dx = (other.0-tip.0)*arrow/span;
                    let dy = (other.1-tip.1)*arrow/span;
                    for side in [-0.27,0.27] {
                        line(tip, (tip.0+dx-side*dy, tip.1+dy+side*dx));
                    }
                }
            }
        } else if kind == Some("center") {
            let delta = (b.0-a.0,b.1-a.1);
            line((a.0-delta.0,a.1-delta.1),b);
            line((a.0-delta.1,a.1+delta.0),(a.0+delta.1,a.1-delta.0));
        } else { line(a,b); }
    }
    if let Some(mut text) = n.find("gr_text").and_then(|t| board_text(t, &|p| p)) {
        if text.layer.is_empty() { text.layer = it.layer.clone(); }
        it.shapes.push(text);
    }
    it
}

/// A graphic primitive (`gr_*` or `fp_*`) with `tf` mapping local to board space.
fn graphic(n: &Node, tf: &dyn Fn(P) -> P) -> Option<Shape> {
    let head = n.head()?;
    if matches!(head, "gr_text" | "fp_text" | "property") { return board_text(n, tf); }
    let kind = head.strip_prefix("gr_").or_else(|| head.strip_prefix("fp_"))?;
    let layer = layer_of(n);
    let w = width_of(n, 0.12);
    let fill = filled(n);
    let prim = match kind {
        "line" => Prim::Line { a: tf(pt(n, "start")?), b: tf(pt(n, "end")?), w },
        "arc" => Prim::Arc { a: tf(pt(n, "start")?), m: tf(pt(n, "mid")?), b: tf(pt(n, "end")?), w },
        "rect" => {
            let (a, b) = (pt(n, "start")?, pt(n, "end")?);
            Prim::Poly { pts: [a, (b.0, a.1), b, (a.0, b.1)].into_iter().map(tf).collect(), closed: true, fill, w }
        }
        "circle" => {
            let (c, e) = (pt(n, "center")?, pt(n, "end")?);
            // A rotation keeps the radius, so only the centre is mapped.
            Prim::Circle { c: tf(c), r: dist(c, e), w, fill }
        }
        "poly" => Prim::Poly { pts: pts(n).into_iter().map(tf).collect(), closed: true, fill, w },
        _ => return None,
    };
    Some(Shape { layer, prim })
}

fn pad(n: &Node, fp_at: P, fp_rot: f64, fp_layer: &str) -> Option<Shape> {
    let kind = n.str_at(2).unwrap_or("smd");
    let shape = n.str_at(3).unwrap_or("rect");
    let local = pt(n, "at")?;
    let pad_rot = n.find("at").and_then(|a| a.num_at(3)).unwrap_or(0.0);
    let centre = {
        let r = rot_down(local, fp_rot);
        (fp_at.0 + r.0, fp_at.1 + r.1)
    };
    let size = n.find("size")?;
    let (w, h) = (size.num_at(1)?, size.num_at(2).unwrap_or_else(|| size.num_at(1).unwrap_or(0.0)));
    let layers: Vec<&str> = n.find("layers").map(|l| l.list().iter().skip(1).filter_map(Node::as_str).collect()).unwrap_or_default();
    let layer = if layers.iter().any(|l| l.starts_with("*.Cu") || l.contains("&")) {
        "F.Cu".to_string()
    } else {
        layers.iter().find(|l| l.ends_with(".Cu")).or(layers.first()).map(|s| s.to_string()).unwrap_or_else(|| fp_layer.to_string())
    };
    let rect = |w: f64, h: f64| -> Vec<P> {
        [(-w / 2.0, -h / 2.0), (w / 2.0, -h / 2.0), (w / 2.0, h / 2.0), (-w / 2.0, h / 2.0)]
            .into_iter()
            .map(|p| {
                let r = rot_down(p, pad_rot);
                (centre.0 + r.0, centre.1 + r.1)
            })
            .collect()
    };
    let prim = match shape {
        "circle" => Prim::Circle { c: centre, r: w / 2.0, w: 0.0, fill: true },
        "oval" => {
            let (long, short) = (w.max(h), w.min(h));
            let half = (long - short) / 2.0;
            let d = if w >= h { (half, 0.0) } else { (0.0, half) };
            let d = rot_down(d, pad_rot);
            Prim::Line { a: (centre.0 - d.0, centre.1 - d.1), b: (centre.0 + d.0, centre.1 + d.1), w: short }
        }
        _ => Prim::Poly { pts: rect(w, h), closed: true, fill: true, w: 0.0 },
    };
    let _ = kind;
    Some(Shape { layer, prim })
}

/// Net names by number from the board's `(net N "name")` table.
type Nets = std::collections::HashMap<i64, String>;

/// The net of a pad/segment/via: `(net 3 "GND")`, `(net 3)` (looked up), or KiCad 9's `(net "GND")`.
fn net_of(n: &Node, nets: &Nets) -> Option<String> {
    let x = n.find("net")?;
    if let Some(name) = x.str_at(2).filter(|s| !s.is_empty()) {
        return Some(name.to_string());
    }
    match x.num_at(1) {
        Some(k) => nets.get(&(k as i64)).cloned().filter(|s| !s.is_empty()),
        None => x.str_at(1).filter(|s| !s.is_empty()).map(str::to_string),
    }
}

fn footprint(n: &Node, nets: &Nets) -> Option<Item> {
    let mut it = Item::new(Kind::Footprint);
    it.lib = n.str_at(1).unwrap_or("").to_string();
    let at = n.find("at")?;
    it.at = (at.num_at(1)?, at.num_at(2)?);
    it.rot = at.num_at(3).unwrap_or(0.0);
    it.layer = layer_of(n);
    it.uuid = uuid_of(n);
    // KiCad 8+: (property "Reference" "R1"); 6/7: (fp_text reference "R1").
    for p in n.find_all("property") {
        match p.str_at(1) {
            Some("Reference") => it.key = p.str_at(2).unwrap_or("").to_string(),
            Some("Value") => it.value = p.str_at(2).unwrap_or("").to_string(),
            Some(k) => {
                it.props.insert(k.to_string(), p.str_at(2).unwrap_or("").to_string());
            }
            None => {}
        }
    }
    for t in n.find_all("fp_text") {
        match t.str_at(1) {
            Some("reference") if it.key.is_empty() => it.key = t.str_at(2).unwrap_or("").to_string(),
            Some("value") if it.value.is_empty() => it.value = t.str_at(2).unwrap_or("").to_string(),
            _ => {}
        }
    }
    let (at_p, rot) = (it.at, it.rot);
    let tf = move |p: P| {
        let r = rot_down(p, rot);
        (at_p.0 + r.0, at_p.1 + r.1)
    };
    let mut labels = Vec::new();
    for c in n.list() {
        if matches!(c.head(), Some("fp_text" | "property")) {
            labels.extend(board_text(c, &tf));
        } else if let Some(s) = graphic(c, &tf) {
            it.shapes.push(s);
        } else if c.head() == Some("pad") {
            if let Some(s) = pad(c, at_p, rot, &it.layer) {
                it.shapes.push(s);
            }
            if let Some(net) = net_of(c, nets) {
                if !it.nets.contains(&net) {
                    it.nets.push(net);
                }
            }
        }
    }
    it.shapes.extend(labels);
    Some(it)
}

pub fn parse_pcb(src: &str) -> Result<Doc, Error> {
    let root = parse(src)?;
    if root.head() != Some("kicad_pcb") {
        return Err(Error::NotKicad("PCB"));
    }
    let id = |p: P| p;
    let nets: Nets = root.list().iter().filter(|n| n.head() == Some("net")).filter_map(|n| Some((n.num_at(1)? as i64, n.str_at(2).unwrap_or("").to_string()))).collect();
    let mut items = Vec::new();
    for n in root.list() {
        match n.head() {
            Some("footprint") | Some("module") => items.extend(footprint(n, &nets)),
            Some("segment") => {
                if let (Some(a), Some(b)) = (pt(n, "start"), pt(n, "end")) {
                    let mut it = Item::new(Kind::Track);
                    it.layer = layer_of(n);
                    it.uuid = uuid_of(n);
                    it.shapes.push(Shape { layer: it.layer.clone(), prim: Prim::Line { a, b, w: n.find("width").and_then(|w| w.num_at(1)).unwrap_or(0.2) } });
                    it.nets.extend(net_of(n, &nets));
                    items.push(it);
                }
            }
            Some("arc") => {
                if let (Some(a), Some(m), Some(b)) = (pt(n, "start"), pt(n, "mid"), pt(n, "end")) {
                    let mut it = Item::new(Kind::Track);
                    it.layer = layer_of(n);
                    it.uuid = uuid_of(n);
                    it.shapes.push(Shape { layer: it.layer.clone(), prim: Prim::Arc { a, m, b, w: n.find("width").and_then(|w| w.num_at(1)).unwrap_or(0.2) } });
                    it.nets.extend(net_of(n, &nets));
                    items.push(it);
                }
            }
            Some("via") => {
                if let Some(c) = pt(n, "at") {
                    let mut it = Item::new(Kind::Via);
                    it.uuid = uuid_of(n);
                    let layers: Vec<&str> = n.find("layers").map(|l| l.list().iter().skip(1).filter_map(Node::as_str).collect()).unwrap_or_default();
                    it.layer = layers.first().copied().unwrap_or("F.Cu").to_string();
                    let d = n.find("size").and_then(|s| s.num_at(1)).unwrap_or(0.6);
                    it.shapes.push(Shape { layer: it.layer.clone(), prim: Prim::Circle { c, r: d / 2.0, w: 0.0, fill: true } });
                    it.nets.extend(net_of(n, &nets));
                    items.push(it);
                }
            }
            Some("dimension") => items.push(dimension(n)),
            Some("zone") => {
                let mut layers = Vec::new();
                let declared = n.find("layers").into_iter().flat_map(|v| v.list().iter().skip(1))
                    .filter_map(Node::as_str).chain(n.find("layer").and_then(|v| v.str_at(1)));
                for name in declared {
                    match name {
                        "F&B.Cu" => layers.extend(["F.Cu", "B.Cu"]),
                        "*.Cu" => {
                            layers.extend(root.find("layers").into_iter().flat_map(|v| v.list())
                                .filter_map(|v| v.str_at(1)).filter(|l| l.ends_with(".Cu")));
                            if layers.is_empty() { layers.extend(["F.Cu", "B.Cu"]); }
                        }
                        _ => layers.push(name),
                    }
                }
                if layers.is_empty() { layers.push("F.Cu"); }
                let layer = layers[0].to_string();
                let mut it = Item::new(Kind::Zone);
                it.uuid = uuid_of(n);
                it.layer = layer.clone();
                it.value = n.find("net_name").and_then(|v| v.str_at(1)).unwrap_or("").to_string();
                if !it.value.is_empty() {
                    it.nets.push(it.value.clone());
                }
                for poly in n.find_all("filled_polygon") {
                    let mut fill_layer = layer_of(poly);
                    if fill_layer.is_empty() { fill_layer = layer.clone(); }
                    it.shapes.push(Shape { layer: fill_layer, prim: Prim::Poly { pts: pts(poly), closed: true, fill: true, w: 0.0 } });
                }
                for poly in n.find_all("polygon") {
                    for layer in &layers {
                        it.shapes.push(Shape { layer: (*layer).into(), prim: Prim::Poly { pts: pts(poly), closed: true, fill: false, w: 0.1 } });
                    }
                }
                items.push(it);
            }
            Some(h) if h.starts_with("gr_") => {
                if let Some(s) = graphic(n, &id) {
                    let mut it = Item::new(Kind::Graphic);
                    it.layer = s.layer.clone();
                    it.uuid = uuid_of(n);
                    it.shapes.push(s);
                    items.push(it);
                }
            }
            _ => {}
        }
    }
    Ok(Doc::new(DocKind::Pcb, items))
}
