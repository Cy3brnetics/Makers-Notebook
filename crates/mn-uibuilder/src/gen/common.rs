//! Helpers shared by the generators: markdown and charts rendered ahead of
//! time, video embed URLs, nav page lists, the collections schema and seed.

use crate::design::{route_params, Collection, Design, Node, Page};
use crate::template::esc_html;
use serde_json::{json, Map, Value};

/// Markdown subset → HTML, every piece of text escaped (same subset as mn-elements.js).
pub fn markdown(src: &str) -> String {
    fn safe_url(u: &str) -> Option<String> {
        let ok = ["http://", "https://", "/", "#", "./", "../"].iter().any(|p| u.to_ascii_lowercase().starts_with(p));
        ok.then(|| u.to_string())
    }
    fn inline(t: &str) -> String {
        let mut out = String::new();
        let chars: Vec<char> = t.chars().collect();
        let mut i = 0;
        let rest = |i: usize| chars[i..].iter().collect::<String>();
        while i < chars.len() {
            let r = rest(i);
            if let Some(rest) = r.strip_prefix("**") {
                if let Some(e) = rest.find("**").filter(|e| *e > 0) {
                    out += &format!("<strong>{}</strong>", esc_html(&rest[..e]));
                    i += rest[..e].chars().count() + 4;
                    continue;
                }
            } else if let Some(rest) = r.strip_prefix('`') {
                if let Some(e) = rest.find('`').filter(|e| *e > 0) {
                    out += &format!("<code>{}</code>", esc_html(&rest[..e]));
                    i += rest[..e].chars().count() + 2;
                    continue;
                }
            } else if r.starts_with('[') {
                if let Some(mid) = r.find("](") {
                    if let Some(end) = r[mid + 2..].find(')') {
                        let url = &r[mid + 2..mid + 2 + end];
                        if !url.contains(char::is_whitespace) && mid > 1 && !r[1..mid].contains(']') {
                            let text = esc_html(&r[1..mid]);
                            out += &match safe_url(url) {
                                Some(u) => format!("<a href=\"{}\"{}>{text}</a>", esc_html(&u), if u.starts_with("http") { " rel=\"noopener noreferrer\"" } else { "" }),
                                None => text,
                            };
                            i += r[..mid + 2 + end + 1].chars().count();
                            continue;
                        }
                    }
                }
            } else if let Some(rest) = r.strip_prefix('*') {
                if let Some(e) = rest.find('*').filter(|e| *e > 0) {
                    out += &format!("<em>{}</em>", esc_html(&rest[..e]));
                    i += rest[..e].chars().count() + 2;
                    continue;
                }
            }
            out += &esc_html(&chars[i].to_string());
            i += 1;
        }
        out
    }
    let is_item = |l: &str| {
        let t = l.trim_start();
        t.starts_with("- ") || t.starts_with("* ") || t.split_once(". ").is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    };
    let strip_item = |l: &str| {
        let t = l.trim_start();
        if t.starts_with("- ") || t.starts_with("* ") {
            t[2..].to_string()
        } else {
            t.split_once(". ").map(|(_, r)| r.to_string()).unwrap_or_default()
        }
    };
    let heading = |l: &str| -> Option<(usize, String)> {
        let hashes = l.chars().take_while(|c| *c == '#').count();
        ((1..=4).contains(&hashes) && l[hashes..].starts_with(' ')).then(|| (hashes, l[hashes + 1..].to_string()))
    };
    let lines: Vec<&str> = src.split('\n').collect();
    let mut out = String::new();
    let mut i = 0;
    while i < lines.len() {
        let l = lines[i];
        if l.starts_with("```") {
            i += 1;
            let mut buf = Vec::new();
            while i < lines.len() && !lines[i].starts_with("```") {
                buf.push(lines[i]);
                i += 1;
            }
            i += 1;
            out += &format!("<pre><code>{}</code></pre>", esc_html(&buf.join("\n")));
        } else if let Some((n, t)) = heading(l) {
            out += &format!("<h{0}>{1}</h{0}>", (n + 1).min(6), inline(&t));
            i += 1;
        } else if is_item(l) {
            let ordered = !l.trim_start().starts_with(['-', '*']);
            let tag = if ordered { "ol" } else { "ul" };
            out += &format!("<{tag}>");
            while i < lines.len() && is_item(lines[i]) {
                out += &format!("<li>{}</li>", inline(&strip_item(lines[i])));
                i += 1;
            }
            out += &format!("</{tag}>");
        } else if l.trim().is_empty() {
            i += 1;
        } else {
            let mut buf = Vec::new();
            while i < lines.len() && !lines[i].trim().is_empty() && !lines[i].starts_with("```") && heading(lines[i]).is_none() && !is_item(lines[i]) {
                buf.push(lines[i]);
                i += 1;
            }
            out += &format!("<p>{}</p>", inline(&buf.join(" ")));
        }
    }
    out
}

/// "label,value" lines.
pub fn pairs(data: &str) -> Vec<(String, f64)> {
    data.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once(',')?;
            let k = k.trim();
            (!k.is_empty()).then(|| (k.to_string(), v.split(',').next().unwrap_or("").trim().parse().unwrap_or(0.0)))
        })
        .collect()
}

fn n1(f: f64) -> String {
    format!("{f:.1}")
}

/// Bar chart SVG (same geometry as mn-elements.js).
pub fn bar_svg(data: &str, label: &str) -> String {
    let d = pairs(data);
    let max = d.iter().map(|p| p.1).fold(1.0_f64, f64::max);
    let bw = 300.0 / d.len().max(1) as f64;
    let mut s = format!("<svg viewBox=\"0 0 300 140\" role=\"img\" aria-label=\"{}\">", esc_html(if label.is_empty() { "Bar chart" } else { label }));
    for (i, (k, v)) in d.iter().enumerate() {
        let h = v / max * 98.0;
        let x = i as f64 * bw;
        s += &format!("<rect class=\"mn-bar\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"2\" />", n1(x + bw * 0.15), n1(115.0 - h), n1(bw * 0.7), n1(h));
        s += &format!("<text x=\"{0}\" y=\"132\" text-anchor=\"middle\" class=\"mn-axis\">{1}</text><text x=\"{0}\" y=\"{2}\" text-anchor=\"middle\" class=\"mn-axis\">{3}</text>", n1(x + bw / 2.0), esc_html(k), n1(112.0 - h), crate::catalog::num(*v));
    }
    s + "</svg>"
}

/// Pie chart SVG and legend.
pub fn pie_svg(data: &str, label: &str) -> String {
    let d = pairs(data);
    let total = d.iter().map(|p| p.1.max(0.0)).sum::<f64>();
    let total = if total == 0.0 { 1.0 } else { total };
    let mut s = format!("<div class=\"mn-pie\"><svg viewBox=\"0 0 120 120\" role=\"img\" aria-label=\"{}\">", esc_html(if label.is_empty() { "Pie chart" } else { label }));
    let mut legend = String::from("<ul class=\"mn-legend\">");
    let mut a0 = -std::f64::consts::FRAC_PI_2;
    let p = |a: f64| format!("{:.2} {:.2}", 60.0 + 50.0 * a.cos(), 60.0 + 50.0 * a.sin());
    for (i, (k, v)) in d.iter().enumerate() {
        let a1 = a0 + v.max(0.0) / total * std::f64::consts::TAU;
        let large = if a1 - a0 > std::f64::consts::PI { 1 } else { 0 };
        let path = if d.len() == 1 { "M60 10 A50 50 0 1 1 59.99 10 Z".to_string() } else { format!("M60 60 L{} A50 50 0 {large} 1 {} Z", p(a0), p(a1)) };
        s += &format!("<path class=\"mn-slice mn-slice-{}\" d=\"{path}\" />", i % 6);
        legend += &format!("<li><span class=\"mn-swatch mn-slice-{}\"></span>{} {}%</li>", i % 6, esc_html(k), (v / total * 100.0).round());
        a0 = a1;
    }
    s + "</svg>" + &legend + "</ul></div>"
}

/// (iframe?, URL) for a video: YouTube and Vimeo become privacy-friendly embeds, other http(s) URLs a <video>.
pub fn video(src: &str) -> (bool, String) {
    let s = src.trim();
    if !(s.starts_with("https://") || s.starts_with("http://")) {
        return (false, String::new());
    }
    let id_chars = |x: &str| x.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect::<String>();
    if let Some(i) = s.find("youtube.com/watch?v=") {
        return (true, format!("https://www.youtube-nocookie.com/embed/{}", id_chars(&s[i + 20..])));
    }
    if let Some(i) = s.find("youtu.be/") {
        return (true, format!("https://www.youtube-nocookie.com/embed/{}", id_chars(&s[i + 9..])));
    }
    if let Some(i) = s.find("vimeo.com/") {
        let id: String = s[i + 10..].chars().take_while(|c| c.is_ascii_digit()).collect();
        if !id.is_empty() {
            return (true, format!("https://player.vimeo.com/video/{id}"));
        }
    }
    (false, s.to_string())
}

pub fn initials(name: &str) -> String {
    name.split_whitespace().filter_map(|w| w.chars().next()).take(2).flat_map(char::to_uppercase).collect()
}

/// Pages a nav component links to: its `pages` prop, else every page without params that is not hidden.
pub fn nav_pages<'a>(d: &'a Design, n: &Node) -> Vec<&'a Page> {
    let chosen: Vec<String> = n.prop("pages").as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
    if chosen.is_empty() {
        d.pages.iter().filter(|p| !p.hidden && route_params(&d.route(p)).is_empty()).collect()
    } else {
        chosen.iter().filter_map(|id| d.page(id)).collect()
    }
}

/// Field metadata as JSON (what the hosts' validators read).
pub fn field_json(f: &crate::design::Field) -> Value {
    let mut o = json!({ "name": f.name, "type": f.ty, "label": f.title() });
    if f.required {
        o["required"] = json!(true);
    }
    if let Some(m) = f.min {
        o["min"] = crate::catalog::num(m);
    }
    if let Some(m) = f.max {
        o["max"] = crate::catalog::num(m);
    }
    if !f.options.is_empty() {
        o["options"] = json!(f.options);
    }
    if !f.r#ref.is_empty() {
        o["ref"] = json!(f.r#ref);
    }
    o
}

/// `{collections: {name: {label, fields: [...]}}}`.
pub fn schema_json(d: &Design) -> Value {
    let mut cols = Map::new();
    for c in &d.collections {
        cols.insert(c.name.clone(), json!({ "label": c.title(), "fields": c.fields.iter().map(field_json).collect::<Vec<_>>() }));
    }
    json!({ "collections": cols })
}

/// Seed records with ids 1.. (records that bring their own id keep it).
pub fn seed_rows(c: &Collection) -> Vec<Value> {
    c.seed
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let mut o: Map<String, Value> = r.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            o.entry("id").or_insert(json!(i + 1));
            Value::Object(o)
        })
        .collect()
}

pub fn seed_json(d: &Design) -> Value {
    Value::Object(d.collections.iter().map(|c| (c.name.clone(), Value::Array(seed_rows(c)))).collect())
}

/// Routes for the client routers.
pub fn routes_json(d: &Design) -> Value {
    Value::Array(d.pages.iter().map(|p| json!({ "id": p.id, "path": d.route(p), "title": p.title, "layout": p.layout })).collect())
}

/// `/items/:id` → `/items/` + param placeholders replaced by `{id}`-style keys for code.
pub fn pascal(s: &str) -> String {
    s.split(['_', '-']).filter(|w| !w.is_empty()).map(|w| {
        let mut c = w.chars();
        c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default()
    }).collect()
}

/// A value shown as text in a cell.
pub fn cell(v: &Value) -> String {
    match v {
        Value::Bool(true) => "Yes".into(),
        Value::Bool(false) => "No".into(),
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn markdown_escapes_and_renders() {
        let h = super::markdown("## Hi <b>\nSome **bold** and *it* and `x<y`\n\n- a\n- [l](https://e.com)\n- [bad](javascript:alert(1))\n\n```\n<script>\n```");
        assert_eq!(h, "<h3>Hi &lt;b&gt;</h3><p>Some <strong>bold</strong> and <em>it</em> and <code>x&lt;y</code></p><ul><li>a</li><li><a href=\"https://e.com\" rel=\"noopener noreferrer\">l</a></li><li>bad)</li></ul><pre><code>&lt;script&gt;</code></pre>");
        assert_eq!(super::video("https://www.youtube.com/watch?v=abc_D-1&t=3"), (true, "https://www.youtube-nocookie.com/embed/abc_D-1".into()));
        assert_eq!(super::video("javascript:x"), (false, String::new()));
        assert!(super::bar_svg("a,1\nb,2", "x").contains("<rect"));
        assert!(super::pie_svg("a,1", "").contains("mn-slice-0"));
        assert_eq!(super::initials("ada lovelace byron"), "AL");
    }
}
