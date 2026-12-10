//! Data mode: structured facts only. JSON-LD (flattened to `key: value`),
//! OpenGraph/meta (description, author, dates, price, availability), a few
//! microdata properties, every data table on the page (two-column and
//! row-header tables as `key: value`), definition lists and `Label: value`
//! lines from the main content.

use serde_json::Value;

use super::clean::{normalize, Vis};
use super::dom::{Dom, NodeId};
use super::render::{Block, Table};

fn clean(s: &str) -> String {
    let markup = (s.contains('<') && s.contains('>')) || (s.contains('&') && s.contains(';'));
    let s = if markup { Dom::parse(&format!("<body>{s}</body>")).text_content(0) } else { s.to_string() };
    let t = normalize(&s).split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() > 400 {
        format!("{}…", t.chars().take(400).collect::<String>())
    } else {
        t
    }
}

fn meta(dom: &Dom, keys: &[&str]) -> Option<String> {
    for k in keys {
        for d in dom.descendants(0) {
            if !dom.is(d, "meta") {
                continue;
            }
            let name = dom.attr(d, "property").or_else(|| dom.attr(d, "name")).or_else(|| dom.attr(d, "itemprop")).unwrap_or("");
            if name.eq_ignore_ascii_case(k) {
                if let Some(c) = dom.attr(d, "content").map(clean).filter(|c| !c.is_empty()) {
                    return Some(c);
                }
            }
        }
    }
    None
}

/// Meta facts: description, canonical URL, type, site, author, dates, price, availability.
pub fn meta_facts(dom: &Dom) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut put = |k: &str, v: Option<String>| {
        if let Some(v) = v.filter(|v| !v.is_empty()) {
            out.push((k.to_string(), v));
        }
    };
    put("description", meta(dom, &["description", "og:description", "twitter:description"]));
    put("type", meta(dom, &["og:type"]));
    put("site", meta(dom, &["og:site_name", "application-name"]));
    let rel_author = dom.descendants(0).find(|&d| dom.attr(d, "rel").is_some_and(|r| r.split_whitespace().any(|t| t == "author")) && dom.is(d, "a")).map(|d| clean(&dom.text_content(d)));
    put("author", meta(dom, &["author", "article:author", "twitter:creator", "dc.creator"]).or(rel_author));
    put("published", meta(dom, &["article:published_time", "datePublished", "date", "dc.date", "pubdate", "publish-date"]));
    put("updated", meta(dom, &["article:modified_time", "og:updated_time", "dateModified", "last-modified"]));
    let price = meta(dom, &["product:price:amount", "og:price:amount", "price"]);
    let cur = meta(dom, &["product:price:currency", "og:price:currency", "priceCurrency"]);
    put("price", price.map(|p| match cur { Some(c) => format!("{p} {c}"), None => p }));
    put("availability", meta(dom, &["product:availability", "og:availability", "availability"]).map(|a| a.rsplit('/').next().unwrap_or(&a).to_string()));
    let canon = dom.descendants(0).find(|&d| dom.is(d, "link") && dom.attr(d, "rel").is_some_and(|r| r.eq_ignore_ascii_case("canonical"))).and_then(|d| dom.attr(d, "href").map(str::to_string));
    put("canonical", canon);
    put("language", dom.find_first("html").and_then(|h| dom.attr(h, "lang").map(str::to_string)));
    out
}

const SKIP_TYPES: &[&str] = &["WebSite", "SearchAction", "SiteNavigationElement", "WPHeader", "WPFooter", "WPSideBar", "ImageObject", "ReadAction", "EntryPoint", "ListItem"];
const SKIP_KEYS: &[&str] = &["image", "logo", "thumbnailUrl", "thumbnail", "potentialAction", "mainEntityOfPage", "speakable", "isPartOf", "@context", "@id", "contentUrl", "embedUrl", "sameAs", "hasPart", "associatedMedia", "video", "primaryImageOfPage", "significantLink", "relatedLink", "inLanguage", "copyrightHolder", "license"];

fn type_name(v: &Value) -> String {
    match v.get("@type") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "),
        _ => String::new(),
    }
}

fn flatten(v: &Value, prefix: &str, out: &mut Vec<(String, String)>, depth: usize) {
    if depth > 5 || out.len() > 120 {
        return;
    }
    match v {
        Value::Object(o) => {
            // A nested thing with just a name: say the name.
            let keys: Vec<&String> = o.keys().filter(|k| !k.starts_with('@')).collect();
            if depth > 0 && keys.len() == 1 && keys[0] == "name" {
                if let Some(n) = o.get("name") {
                    out.push((prefix.to_string(), clean(&scalar(n))));
                }
                return;
            }
            for (k, x) in o {
                if k.starts_with('@') || SKIP_KEYS.contains(&k.as_str()) {
                    continue;
                }
                if k == "url" && depth > 0 {
                    continue;
                }
                let p = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                flatten(x, &p, out, depth + 1);
            }
        }
        Value::Array(a) => {
            if a.iter().all(|x| !x.is_object() && !x.is_array()) {
                let s: Vec<String> = a.iter().take(12).map(|x| clean(&scalar(x))).filter(|s| !s.is_empty()).collect();
                if !s.is_empty() {
                    out.push((prefix.to_string(), s.join(", ")));
                }
            } else if a.len() == 1 {
                flatten(&a[0], prefix, out, depth + 1);
            } else {
                for (i, x) in a.iter().enumerate().take(25) {
                    flatten(x, &format!("{prefix}.{}", i + 1), out, depth + 1);
                }
            }
        }
        Value::Null => {}
        x => {
            let mut s = clean(&scalar(x));
            // Enumerations are schema.org URLs: "https://schema.org/InStock" says "InStock".
            for pre in ["https://schema.org/", "http://schema.org/"] {
                if let Some(r) = s.strip_prefix(pre) {
                    s = r.to_string();
                }
            }
            // Data mode is facts, not prose: long text fields are cut (min mode has the text).
            let last = prefix.rsplit('.').next().unwrap_or(prefix);
            if matches!(last, "text" | "articleBody" | "description" | "reviewBody" | "abstract" | "comment") && s.chars().count() > 160 {
                s = format!("{}…", s.chars().take(160).collect::<String>().trim_end());
            }
            if !s.is_empty() && !s.starts_with("http") || prefix == "url" {
                out.push((prefix.to_string(), s));
            }
        }
    }
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn things(v: &Value, out: &mut Vec<Value>) {
    match v {
        Value::Array(a) => a.iter().for_each(|x| things(x, out)),
        Value::Object(o) => {
            if let Some(g) = o.get("@graph") {
                things(g, out);
            } else {
                out.push(v.clone());
            }
        }
        _ => {}
    }
}

/// JSON-LD objects as (type, facts).
pub fn json_ld(dom: &Dom) -> Vec<(String, Vec<(String, String)>)> {
    let mut objs = Vec::new();
    for d in dom.descendants(0) {
        if dom.is(d, "script") && dom.attr(d, "type").is_some_and(|t| t.trim().eq_ignore_ascii_case("application/ld+json")) {
            let raw = dom.text_content(d);
            let raw = raw.trim().trim_start_matches("<!--").trim_end_matches("-->").trim();
            if let Ok(v) = serde_json::from_str::<Value>(raw) {
                things(&v, &mut objs);
            }
        }
    }
    let mut out = Vec::new();
    for o in objs {
        let ty = type_name(&o);
        if ty.is_empty() || ty.split(", ").all(|t| SKIP_TYPES.contains(&t)) {
            continue;
        }
        let mut facts = Vec::new();
        match ty.as_str() {
            "BreadcrumbList" => {
                let names: Vec<String> = o.get("itemListElement").and_then(|l| l.as_array()).map(|a| a.iter().filter_map(|i| i.get("name").or_else(|| i.get("item").and_then(|x| x.get("name"))).map(|n| clean(&scalar(n)))).collect()).unwrap_or_default();
                if !names.is_empty() {
                    facts.push(("path".to_string(), names.join(" > ")));
                }
            }
            "FAQPage" => {
                for q in o.get("mainEntity").map(|m| if let Value::Array(a) = m { a.clone() } else { vec![m.clone()] }).unwrap_or_default() {
                    let name = q.get("name").map(|n| clean(&scalar(n))).unwrap_or_default();
                    let ans = q.get("acceptedAnswer").and_then(|a| a.get("text")).map(|t| clean(&scalar(t))).unwrap_or_default();
                    if !name.is_empty() {
                        facts.push((format!("Q: {name}"), ans));
                    }
                }
            }
            _ => flatten(&o, "", &mut facts, 0),
        }
        if !facts.is_empty() {
            out.push((ty, facts));
        }
    }
    out
}

const MICRODATA: &[&str] = &["name", "sku", "mpn", "gtin", "gtin8", "gtin12", "gtin13", "gtin14", "brand", "model", "price", "priceCurrency", "availability", "ratingValue", "reviewCount", "color", "weight", "width", "height", "depth", "datePublished", "dateModified", "author", "upvoteCount", "answerCount"];

pub fn microdata(dom: &Dom, vis: &[Vis]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for d in dom.descendants(0) {
        let Some(p) = dom.attr(d, "itemprop") else { continue };
        if !MICRODATA.contains(&p) || dom.attr(d, "itemscope").is_some() {
            continue;
        }
        let v = dom.attr(d, "content").or_else(|| dom.attr(d, "datetime")).or_else(|| if dom.is(d, "link") { dom.attr(d, "href") } else { None }).map(str::to_string).or_else(|| {
            if vis[d] == Vis::Shown {
                Some(dom.text_content(d))
            } else {
                None
            }
        });
        let Some(v) = v.map(|v| clean(&v)) else { continue };
        let v = if p == "availability" { v.rsplit('/').next().unwrap_or(&v).to_string() } else { v };
        if v.is_empty() || v.chars().count() > 120 || out.iter().any(|(k, x)| k == p && *x == v) {
            continue;
        }
        out.push((p.to_string(), v));
        if out.len() >= 30 {
            break;
        }
    }
    out
}

/// Text without `[n]` link markers.
pub fn strip_markers(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('[') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let digits = after.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 && after[digits..].starts_with(']') {
            rest = &after[digits + 1..];
        } else {
            out.push('[');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// `Label: value` lines in text blocks (spec sheets written as prose).
/// A line that is one link (an icon link's label) is not a fact.
pub fn label_values(blocks: &[Block]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut take = |line: &str| {
        let one_link = line.trim_end().ends_with(']') && line.matches('[').count() == 1 && strip_markers(line) != line;
        if one_link {
            return;
        }
        let line = strip_markers(line);
        let Some((k, v)) = line.split_once(": ") else { return };
        let (k, v) = (k.trim().trim_start_matches("- "), v.trim());
        let words = k.split_whitespace().count();
        let ok_key = (2..=40).contains(&k.chars().count()) && words <= 5 && k.chars().next().is_some_and(|c| c.is_alphabetic()) && !k.contains(['.', '!', '?', '`', '[']);
        if ok_key && !v.is_empty() && v.chars().count() <= 120 && v.split_whitespace().count() <= 12 {
            out.push((k.to_string(), v.to_string()));
        }
    };
    for b in blocks {
        match b {
            Block::Para(t) => t.lines().for_each(&mut take),
            Block::List(items) => items.iter().for_each(|i| take(&i.text)),
            _ => {}
        }
    }
    out
}

/// Is this table a key/value sheet? (two columns, or a header column of `<th>`)
pub fn kv_pairs(t: &Table) -> Option<Vec<(String, String)>> {
    let width = t.header.len().max(t.rows.iter().map(Vec::len).max().unwrap_or(0));
    if width != 2 || t.rows.is_empty() {
        return None;
    }
    if !t.header.is_empty() && !t.header.iter().all(|h| h.is_empty() || matches!(h.to_lowercase().as_str(), "property" | "value" | "parameter" | "spec" | "specification" | "feature" | "attribute" | "key" | "name" | "item" | "details")) {
        return None;
    }
    Some(t.rows.iter().map(|r| (r[0].clone(), r.get(1).cloned().unwrap_or_default())).collect())
}

pub fn tables_in(dom: &Dom, vis: &[Vis], boiler: &[bool]) -> Vec<NodeId> {
    let mut out = Vec::new();
    for d in dom.descendants(dom.body()) {
        if !dom.is(d, "table") || vis[d] != Vis::Shown || boiler[d] {
            continue;
        }
        if dom.ancestors(d).any(|a| vis[a] == Vis::Hidden || boiler[a]) {
            continue;
        }
        out.push(d);
    }
    out
}
