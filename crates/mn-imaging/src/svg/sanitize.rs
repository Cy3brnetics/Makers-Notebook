//! SVG sanitizer, run before every parse, render and edit, and again before
//! writing. Removes active content and external references; refuses DTDs
//! with entities (the parser never expands custom entities).

use super::dom::{self, Doc, Element, Node};

/// Elements removed with their whole subtree.
const DROP_ELEMENTS: &[&str] = &[
    "script",
    "foreignobject",
    "iframe",
    "embed",
    "object",
    "handler",
    "listener",
    "audio",
    "video",
    "canvas",
    "applet",
    "frame",
    "frameset",
    "base",
    "link",
    "meta",
];

const ANIMATION: &[&str] = &["set", "animate", "animatemotion", "animatecolor", "animatetransform"];

/// Parse and sanitize. Returns the clean document and what was removed.
pub fn sanitize_str(src: &str) -> Result<(Doc, Vec<String>), String> {
    let mut doc = dom::parse(src)?;
    if doc.root.local() != "svg" {
        return Err(format!("root element is <{}>, not <svg>", doc.root.name));
    }
    let mut report: Vec<String> = doc.skipped.iter().map(|s| format!("removed {s}")).collect();
    doc.skipped.clear();
    sanitize_element(&mut doc.root, &mut report);
    Ok((doc, report))
}

/// Sanitize an already-parsed document in place.
pub fn sanitize_doc(doc: &mut Doc) -> Vec<String> {
    let mut report = Vec::new();
    sanitize_element(&mut doc.root, &mut report);
    report
}

/// Sanitize and serialize (convenience for writers).
pub fn clean(src: &str) -> Result<String, String> {
    Ok(sanitize_str(src)?.0.serialize())
}

fn sanitize_element(el: &mut Element, report: &mut Vec<String>) {
    let tag = el.local();
    let is_use = tag == "use";
    let is_image = tag == "image" || tag == "feimage";
    el.attrs.retain_mut(|(k, v)| {
        let lk = k.to_ascii_lowercase();
        let local = lk.rsplit(':').next().unwrap_or(&lk).to_string();
        if local.starts_with("on") {
            report.push(format!("removed event attribute {k} on <{tag}>"));
            return false;
        }
        if lk == "xml:base" {
            report.push("removed xml:base".into());
            return false;
        }
        let compact: String = v.chars().filter(|c| !c.is_whitespace() && !c.is_control()).collect::<String>().to_ascii_lowercase();
        if compact.contains("javascript:") || compact.contains("vbscript:") {
            report.push(format!("removed script URL in {k} on <{tag}>"));
            return false;
        }
        if local == "href" || local == "src" {
            if allowed_href(v, is_use, is_image) {
                return true;
            }
            report.push(format!("removed external reference {k}={:?} on <{tag}>", truncate(v, 60)));
            return false;
        }
        if lk == "style" {
            let (c, changed) = clean_css(v);
            if changed {
                report.push(format!("cleaned style attribute on <{tag}>"));
                *v = c;
            }
            return true;
        }
        if compact.contains("url(") {
            let (c, changed) = clean_css(v);
            if changed {
                report.push(format!("removed external url() in {k} on <{tag}>"));
                return false;
            }
            *v = c;
        }
        true
    });
    el.children.retain_mut(|c| match c {
        Node::El(e) => {
            let t = e.local();
            if DROP_ELEMENTS.contains(&t.as_str()) {
                report.push(format!("removed <{}>", e.name));
                return false;
            }
            if ANIMATION.contains(&t.as_str()) {
                let target = e.attr("attributeName").unwrap_or("").to_ascii_lowercase();
                let t_local = target.rsplit(':').next().unwrap_or("").to_string();
                if t_local == "href" || t_local.starts_with("on") || t_local == "style" {
                    report.push(format!("removed <{}> animating {target}", e.name));
                    return false;
                }
            }
            sanitize_element(e, report);
            true
        }
        _ => true,
    });
    if tag == "style" {
        for c in el.children.iter_mut() {
            if let Node::Text(t) | Node::Cdata(t) = c {
                let (n, changed) = clean_css(t);
                if changed {
                    report.push("cleaned <style> sheet".into());
                    *t = n;
                }
            }
        }
    }
}

fn truncate(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// `#id` everywhere; `data:image/{png,jpeg,gif,webp};base64,` on images only.
pub fn allowed_href(v: &str, is_use: bool, is_image: bool) -> bool {
    let v = v.trim();
    if let Some(id) = v.strip_prefix('#') {
        return !id.is_empty() && id.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'));
    }
    if is_use || !is_image {
        return false;
    }
    let lower = v.to_ascii_lowercase();
    ["data:image/png;base64,", "data:image/jpeg;base64,", "data:image/jpg;base64,", "data:image/gif;base64,", "data:image/webp;base64,"]
        .iter()
        .any(|p| lower.starts_with(p))
}

/// Neutralise CSS: non-local `url()` becomes `none`; `@import`,
/// `expression(`, `javascript:`, `behavior`, `-moz-binding` are removed.
/// Returns (clean, changed).
pub fn clean_css(s: &str) -> (String, bool) {
    let mut out = String::with_capacity(s.len());
    let mut changed = false;
    let lower = s.to_ascii_lowercase();
    let mut i = 0;
    while i < s.len() {
        let rest = &lower[i..];
        if rest.starts_with("url(") {
            let close = rest.find(')');
            let inner_end = close.map(|e| i + e).unwrap_or(s.len());
            let end = close.map(|e| i + e + 1).unwrap_or(s.len());
            let inner = s[i + 4..inner_end].trim().trim_matches(['"', '\'']).trim();
            if inner.starts_with('#') && !inner.contains(['(', ')', '\\']) {
                out.push_str(&s[i..end]);
            } else {
                out.push_str("none");
                changed = true;
            }
            i = end;
            continue;
        }
        if rest.starts_with("@import") {
            let end = rest.find([';', '\n']).map(|e| i + e + 1).unwrap_or(s.len());
            changed = true;
            i = end;
            continue;
        }
        let mut hit = false;
        for bad in ["expression(", "javascript:", "vbscript:", "behavior", "-moz-binding"] {
            if rest.starts_with(bad) {
                out.push_str("blocked");
                i += bad.len();
                changed = true;
                hit = true;
                break;
            }
        }
        if hit {
            continue;
        }
        // Copy one char (UTF-8 safe).
        let ch = s[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    // A backslash escape could hide a keyword from the scan above.
    if out.contains('\\') {
        out = out.replace('\\', "");
        changed = true;
    }
    (out, changed)
}
