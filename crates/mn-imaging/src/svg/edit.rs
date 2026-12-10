//! Safe SVG edits through the DOM: every edit loads, sanitizes, changes,
//! sanitizes again, and writes to a policy-checked `.svg` path.

use super::dom::{select, Doc, Element, Node, Selector};
use super::path;
use crate::ctx::{num, opt_bool, opt_str, req_str, Ctx};
use serde_json::{json, Value};

/// Load, apply `f`, re-sanitize, write. `output` defaults to `path`
/// (in-place edits still need `overwrite: true`).
fn edit(ctx: &Ctx, args: &Value, tool: &str, f: impl FnOnce(&mut Doc) -> Result<Value, String>) -> Result<Value, String> {
    let rel = req_str(args, "path")?;
    let out = opt_str(args, "output").unwrap_or(rel);
    super::check_svg_out(out)?;
    let (norm, mut doc, mut report) = super::load_svg(ctx, rel)?;
    let mut result = f(&mut doc)?;
    report.extend(super::sanitize::sanitize_doc(&mut doc));
    let text = doc.serialize();
    // The output must parse again (guards against any serializer slip).
    super::sanitize::sanitize_str(&text).map_err(|e| format!("internal: edited SVG does not re-parse: {e}"))?;
    let written = ctx.write_output(tool, out, text.as_bytes(), opt_bool(args, "overwrite", false))?;
    if let Some(o) = result.as_object_mut() {
        o.insert("path".into(), json!(norm));
        o.insert("written".into(), written);
        if !report.is_empty() {
            o.insert("sanitized".into(), json!(report));
        }
    }
    Ok(result)
}

fn selector(args: &Value) -> Result<Selector, String> {
    Selector::parse(req_str(args, "selector")?)
}

fn targets(doc: &Doc, sel: &Selector) -> Result<Vec<Vec<usize>>, String> {
    let t = select(&doc.root, sel);
    if t.is_empty() {
        return Err("selector matched no elements".into());
    }
    if t.len() > 1000 {
        return Err("selector matched more than 1000 elements".into());
    }
    Ok(t)
}

pub fn valid_name(n: &str) -> Result<(), String> {
    let ok = !n.is_empty()
        && n.len() <= 64
        && n.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'));
    if !ok {
        return Err(format!("attribute name {n:?} is not allowed"));
    }
    let l = n.to_ascii_lowercase();
    let local = l.rsplit(':').next().unwrap_or(&l);
    if local.starts_with("on") || l == "xml:base" || l.starts_with("xmlns") {
        return Err(format!("attribute {n:?} cannot be set"));
    }
    Ok(())
}

pub fn valid_id(s: &str) -> Result<(), String> {
    if s.is_empty()
        || s.len() > 64
        || !s.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        || !s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err(format!("id/class {s:?} must be letters, digits, _ - . (starting with a letter)"));
    }
    Ok(())
}

fn valid_value(v: &str) -> Result<(), String> {
    if v.len() > 100_000 {
        return Err("value is too long".into());
    }
    if v.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
        return Err("value contains control characters".into());
    }
    Ok(())
}

/// A paint value: hex, a CSS colour keyword, none, currentColor, url(#id).
pub fn valid_paint(v: &str) -> Result<(), String> {
    let v = v.trim();
    let ok = crate::color::parse_hex(v).is_some()
        || (v.len() <= 24 && v.chars().all(|c| c.is_ascii_alphabetic()))
        || (v.starts_with("url(#") && v.ends_with(')') && valid_id(&v[5..v.len() - 1]).is_ok())
        || (v.starts_with("rgb(") && v.ends_with(')') && v[4..v.len() - 1].chars().all(|c| c.is_ascii_digit() || matches!(c, ',' | ' ' | '%' | '.')));
    if ok {
        Ok(())
    } else {
        Err(format!("colour {v:?} must be #rrggbb, a colour name, none, rgb(...) or url(#id)"))
    }
}

pub fn svg_set_attr(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let sel = selector(args)?;
    let name = req_str(args, "attr")?.to_string();
    valid_name(&name)?;
    let value = match args.get("value") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => return Err("\"value\" must be a string, number or null (null removes the attribute)".into()),
    };
    if let Some(v) = &value {
        valid_value(v)?;
        let l = name.to_ascii_lowercase();
        if (l == "href" || l.ends_with(":href")) && !v.starts_with('#') {
            return Err("href may only point at a local #id".into());
        }
        if l == "id" {
            valid_id(v)?;
        }
        if l == "d" {
            path::parse_path(v)?;
        }
        if l == "transform" {
            path::parse_transform(v)?;
        }
    }
    edit(ctx, args, "svg_set_attr", |doc| {
        let t = targets(doc, &sel)?;
        if name == "id" && t.len() > 1 && value.is_some() {
            return Err("an id must be unique; the selector matched several elements".into());
        }
        for p in &t {
            let e = doc.root.at_mut(p).ok_or("internal: lost element")?;
            match &value {
                Some(v) => e.set_attr(&name, v),
                None => {
                    e.remove_attr(&name);
                }
            }
        }
        Ok(json!({ "changed": t.len() }))
    })
}

fn n(o: &Value, k: &str) -> Result<Option<String>, String> {
    match o.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let x = v.as_f64().ok_or_else(|| format!("{k} must be a number"))?;
            if !x.is_finite() || x.abs() > 1e7 {
                return Err(format!("{k} is out of range"));
            }
            Ok(Some(path::fmt(x, 4)))
        }
    }
}

/// Style keys accepted by add_shape / set_style: (arg, attribute).
const STYLE_KEYS: &[(&str, &str)] = &[
    ("fill", "fill"),
    ("stroke", "stroke"),
    ("stroke_width", "stroke-width"),
    ("opacity", "opacity"),
    ("fill_opacity", "fill-opacity"),
    ("stroke_opacity", "stroke-opacity"),
    ("font_family", "font-family"),
    ("font_size", "font-size"),
    ("font_weight", "font-weight"),
    ("text_anchor", "text-anchor"),
    ("stroke_linecap", "stroke-linecap"),
    ("stroke_linejoin", "stroke-linejoin"),
    ("stroke_dasharray", "stroke-dasharray"),
];

/// Validated (property, value) pairs from style arguments.
fn style_pairs(o: &Value) -> Result<Vec<(&'static str, String)>, String> {
    let mut out = Vec::new();
    for (arg, prop) in STYLE_KEYS {
        let Some(v) = o.get(*arg) else { continue };
        if v.is_null() {
            continue;
        }
        let s = match v {
            Value::Number(x) => {
                let f = x.as_f64().unwrap_or(0.0);
                if !(0.0..=10_000.0).contains(&f) {
                    return Err(format!("{arg} is out of range"));
                }
                path::fmt(f, 4)
            }
            Value::String(s) => s.trim().to_string(),
            _ => return Err(format!("{arg} must be a string or number")),
        };
        match *arg {
            "fill" | "stroke" => valid_paint(&s)?,
            "opacity" | "fill_opacity" | "stroke_opacity" => {
                let f: f64 = s.parse().map_err(|_| format!("{arg} must be 0..1"))?;
                if !(0.0..=1.0).contains(&f) {
                    return Err(format!("{arg} must be 0..1"));
                }
            }
            "stroke_width" | "font_size" => {
                let num = s.trim_end_matches("px").trim_end_matches("mm").trim_end_matches("pt");
                num.parse::<f64>().map_err(|_| format!("{arg} must be a number (optionally px, mm or pt)"))?;
            }
            "font_family" if s.len() > 100 || !s.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | ',' | '-' | '\'' | '"')) => return Err("font_family may contain letters, digits, spaces, commas, quotes and -".into()),
            "stroke_dasharray" if s.len() > 100 || !s.chars().all(|c| c.is_ascii_digit() || matches!(c, ' ' | ',' | '.')) && s != "none" => return Err("stroke_dasharray must be numbers or none".into()),
            "font_weight" if !matches!(s.as_str(), "normal" | "bold" | "lighter" | "bolder" | "100" | "200" | "300" | "400" | "500" | "600" | "700" | "800" | "900") => return Err("font_weight must be normal, bold or 100..900".into()),
            "text_anchor" if !matches!(s.as_str(), "start" | "middle" | "end") => return Err("text_anchor must be start, middle or end".into()),
            "stroke_linecap" if !matches!(s.as_str(), "butt" | "round" | "square") => return Err("stroke_linecap must be butt, round or square".into()),
            "stroke_linejoin" if !matches!(s.as_str(), "miter" | "round" | "bevel") => return Err("stroke_linejoin must be miter, round or bevel".into()),
            _ => {}
        }
        out.push((*prop, s));
    }
    Ok(out)
}

fn points_attr(v: &Value) -> Result<String, String> {
    match v {
        Value::Array(a) => {
            if a.len() < 2 || a.len() > 100_000 {
                return Err("points needs 2 to 100000 [x, y] pairs".into());
            }
            let mut s = Vec::new();
            for p in a {
                let (x, y) = crate::ctx::point(p).ok_or("points must be [x, y] pairs")?;
                s.push(format!("{},{}", path::fmt(x, 4), path::fmt(y, 4)));
            }
            Ok(s.join(" "))
        }
        Value::String(s) => {
            let r = path::round_list(s, 6);
            if r == *s && !s.chars().all(|c| c.is_ascii_digit() || matches!(c, ' ' | ',' | '.' | '-' | 'e' | 'E' | '+')) {
                return Err("points must be numbers".into());
            }
            Ok(s.clone())
        }
        _ => Err("points must be a list of [x, y]".into()),
    }
}

const SHAPE_GEOM: &[(&str, &[&str])] = &[
    ("rect", &["x", "y", "width", "height", "rx", "ry"]),
    ("circle", &["cx", "cy", "r"]),
    ("ellipse", &["cx", "cy", "rx", "ry"]),
    ("line", &["x1", "y1", "x2", "y2"]),
    ("polyline", &[]),
    ("polygon", &[]),
    ("path", &[]),
    ("text", &["x", "y"]),
    ("g", &[]),
];

pub fn svg_add_shape(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let shape = req_str(args, "shape")?;
    let geom = SHAPE_GEOM.iter().find(|(s, _)| *s == shape).map(|(_, g)| *g).ok_or_else(|| {
        format!("shape must be one of: {}", SHAPE_GEOM.iter().map(|s| s.0).collect::<Vec<_>>().join(", "))
    })?;
    let mut el = Element::new(shape);
    let empty = json!({});
    let a = args.get("attrs").unwrap_or(&empty);
    if !a.is_object() {
        return Err("\"attrs\" must be an object".into());
    }
    for k in geom {
        if let Some(v) = n(a, k)? {
            el.set_attr(k, &v);
        }
    }
    match shape {
        "rect" if el.attr("width").is_none() || el.attr("height").is_none() => return Err("rect needs width and height".into()),
        "circle" if el.attr("r").is_none() => return Err("circle needs r".into()),
        "ellipse" if el.attr("rx").is_none() || el.attr("ry").is_none() => return Err("ellipse needs rx and ry".into()),
        "polyline" | "polygon" => {
            let p = a.get("points").ok_or("polyline/polygon need points")?;
            el.set_attr("points", &points_attr(p)?);
        }
        "path" => {
            let d = a.get("d").and_then(Value::as_str).ok_or("path needs d")?;
            let segs = path::parse_path(d)?;
            el.set_attr("d", &path::write_path(&segs, 4));
        }
        "text" => {
            let t = a.get("text").and_then(Value::as_str).ok_or("text needs \"text\"")?;
            if t.chars().count() > 500 || t.chars().any(char::is_control) {
                return Err("text must be at most 500 characters without control characters".into());
            }
            el.children.push(Node::Text(t.to_string()));
        }
        _ => {}
    }
    if let Some(id) = opt_str(args, "id") {
        valid_id(id)?;
        el.set_attr("id", id);
    }
    if let Some(c) = opt_str(args, "class") {
        for part in c.split_whitespace() {
            valid_id(part)?;
        }
        el.set_attr("class", c);
    }
    if let Some(t) = opt_str(args, "transform") {
        path::parse_transform(t)?;
        el.set_attr("transform", t);
    }
    let style = args.get("style").unwrap_or(&empty);
    for (prop, v) in style_pairs(style)? {
        el.set_attr(prop, &v);
    }
    if shape != "g" && shape != "text" && el.attr("fill").is_none() && el.attr("stroke").is_none() {
        el.set_attr("fill", "none");
        el.set_attr("stroke", "#000000");
    }
    let parent = opt_str(args, "parent").map(Selector::parse).transpose()?;
    edit(ctx, args, "svg_add_shape", move |doc| {
        if let Some(id) = el.attr("id") {
            let mut dup = false;
            doc.root.walk(&mut |e| dup |= e.attr("id") == Some(id));
            if dup {
                return Err(format!("id {id:?} already exists"));
            }
        }
        let target = match &parent {
            Some(s) => {
                let t = targets(doc, s)?;
                if t.len() != 1 {
                    return Err("parent selector must match exactly one element".into());
                }
                t.into_iter().next().unwrap_or_default()
            }
            None => Vec::new(),
        };
        let p = doc.root.at_mut(&target).ok_or("internal: lost parent")?;
        p.children.push(Node::El(el.clone()));
        let mut s = String::new();
        el.write(&mut s);
        Ok(json!({ "added": s }))
    })
}

pub fn svg_remove(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let sel = selector(args)?;
    edit(ctx, args, "svg_remove", |doc| {
        let mut t = targets(doc, &sel)?;
        if t.iter().any(|p| p.is_empty()) {
            return Err("cannot remove the root <svg>".into());
        }
        // Remove deepest/last first so earlier paths stay valid; skip
        // elements whose ancestor is also being removed.
        t.sort();
        let mut kept: Vec<Vec<usize>> = Vec::new();
        for p in t {
            if !kept.iter().any(|k| p.starts_with(k)) {
                kept.push(p);
            }
        }
        let count = kept.len();
        for p in kept.iter().rev() {
            let (last, parent) = p.split_last().ok_or("internal")?;
            let par = doc.root.at_mut(parent).ok_or("internal: lost parent")?;
            par.children.remove(*last);
        }
        Ok(json!({ "removed": count }))
    })
}

/// `op`: translate | scale | rotate. Prepended, so it acts in the parent's
/// coordinates after the element's own transform.
pub fn svg_transform(ctx: &Ctx, args: &Value, op: &str) -> Result<Value, String> {
    let sel = selector(args)?;
    let t = match op {
        "translate" => format!("translate({} {})", path::fmt(num(args, "dx", 0.0, -1e6, 1e6)?, 4), path::fmt(num(args, "dy", 0.0, -1e6, 1e6)?, 4)),
        "scale" => {
            let sx = num(args, "sx", 1.0, -1000.0, 1000.0)?;
            let sy = num(args, "sy", sx, -1000.0, 1000.0)?;
            if sx == 0.0 || sy == 0.0 {
                return Err("scale cannot be 0".into());
            }
            match (args.get("cx"), args.get("cy")) {
                (Some(_), Some(_)) => {
                    let cx = num(args, "cx", 0.0, -1e6, 1e6)?;
                    let cy = num(args, "cy", 0.0, -1e6, 1e6)?;
                    format!(
                        "translate({} {}) scale({} {}) translate({} {})",
                        path::fmt(cx, 4),
                        path::fmt(cy, 4),
                        path::fmt(sx, 6),
                        path::fmt(sy, 6),
                        path::fmt(-cx, 4),
                        path::fmt(-cy, 4)
                    )
                }
                _ => format!("scale({} {})", path::fmt(sx, 6), path::fmt(sy, 6)),
            }
        }
        "rotate" => {
            let deg = num(args, "degrees", 0.0, -3600.0, 3600.0)?;
            let cx = num(args, "cx", 0.0, -1e6, 1e6)?;
            let cy = num(args, "cy", 0.0, -1e6, 1e6)?;
            format!("rotate({} {} {})", path::fmt(deg, 4), path::fmt(cx, 4), path::fmt(cy, 4))
        }
        _ => return Err("unknown transform".into()),
    };
    let tool = match op {
        "translate" => "svg_move",
        "scale" => "svg_scale",
        _ => "svg_rotate",
    };
    edit(ctx, args, tool, |doc| {
        let ts = targets(doc, &sel)?;
        if ts.iter().any(|p| p.is_empty()) {
            return Err("transform the content, not the root <svg> (select a group or shapes)".into());
        }
        for p in &ts {
            let e = doc.root.at_mut(p).ok_or("internal")?;
            let new = match e.attr("transform") {
                Some(old) if !old.trim().is_empty() => format!("{t} {old}"),
                _ => t.clone(),
            };
            e.set_attr("transform", &new);
        }
        Ok(json!({ "changed": ts.len(), "transform": t }))
    })
}

pub fn svg_set_style(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let sel = selector(args)?;
    let pairs = style_pairs(args)?;
    if pairs.is_empty() {
        return Err(format!("give at least one of: {}", STYLE_KEYS.iter().map(|k| k.0).collect::<Vec<_>>().join(", ")));
    }
    edit(ctx, args, "svg_set_style", |doc| {
        let ts = targets(doc, &sel)?;
        for p in &ts {
            let e = doc.root.at_mut(p).ok_or("internal")?;
            let mut decls: Vec<(String, String)> = e
                .attr("style")
                .unwrap_or("")
                .split(';')
                .filter_map(|d| d.split_once(':').map(|(k, v)| (k.trim().to_string(), v.trim().to_string())))
                .filter(|(k, _)| !k.is_empty())
                .collect();
            for (prop, v) in &pairs {
                if let Some(d) = decls.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(prop)) {
                    d.1 = v.clone();
                } else {
                    decls.push((prop.to_string(), v.clone()));
                }
            }
            let s = decls.iter().map(|(k, v)| format!("{k}:{v}")).collect::<Vec<_>>().join(";");
            e.set_attr("style", &s);
        }
        Ok(json!({ "changed": ts.len(), "style": pairs.iter().map(|(k, v)| format!("{k}:{v}")).collect::<Vec<_>>() }))
    })
}

const TEXT_TAGS: &[&str] = &["text", "tspan", "textpath", "title", "desc"];

pub fn svg_text_replace(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let find = req_str(args, "find")?.to_string();
    let replace = req_str(args, "replace")?.to_string();
    if find.is_empty() || find.chars().count() > 500 || replace.chars().count() > 2000 {
        return Err("find must be 1-500 characters, replace at most 2000".into());
    }
    if replace.chars().any(|c| c.is_control() && c != '\n') {
        return Err("replace contains control characters".into());
    }
    let sel = opt_str(args, "selector").map(Selector::parse).transpose()?;
    edit(ctx, args, "svg_text_replace", |doc| {
        let mut count = 0usize;
        fn go(e: &mut Element, inside: bool, sel: &Option<Selector>, find: &str, rep: &str, count: &mut usize) {
            let here = inside || sel.as_ref().is_some_and(|s| s.matches(e)) || sel.is_none();
            let is_text = TEXT_TAGS.contains(&e.local().as_str());
            for c in e.children.iter_mut() {
                match c {
                    Node::Text(t) | Node::Cdata(t) if here && is_text && t.contains(find) => {
                        *count += t.matches(find).count();
                        *t = t.replace(find, rep);
                    }
                    Node::El(x) => go(x, here && sel.is_some(), sel, find, rep, count),
                    _ => {}
                }
            }
        }
        go(&mut doc.root, false, &sel, &find, &replace, &mut count);
        if count == 0 {
            return Err(format!("{find:?} was not found in any text element"));
        }
        Ok(json!({ "replacements": count }))
    })
}
