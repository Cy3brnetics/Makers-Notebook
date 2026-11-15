//! BOM sources and expansion (§3.15.3).
//!
//! Markdown BOM notes:
//!
//! ```text
//! - @part-sku(R-10K-0603) x4 R1-R4
//! - @part-sku(ESP32-S3-WROOM-1)          one unit
//! - @part-sku(SIM7600, 1) [variant:pro]  only in the `pro` variant
//! - @bom(bom/gantry.md) x2               sub-assembly, twice
//! ```
//!
//! Every reference outside a code fence counts; the same SKU on several
//! lines adds up. Quantity: `x4`, `×4`, `*4` after the reference, or a second
//! argument `@part-sku(SKU, 4)`. Default 1.
//!
//! CSV BOMs: a header row with `sku` (or `mpn`) and `qty`; optional
//! `variant` (comma or space separated) and `ref`. A SKU of `bom:path`
//! is a sub-assembly.

use regex::Regex;
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(tag = "by", content = "id", rename_all = "snake_case")]
pub enum PartKey {
    Sku(String),
    Mpn(String),
}

impl std::fmt::Display for PartKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PartKey::Sku(s) => write!(f, "{s}"),
            PartKey::Mpn(s) => write!(f, "mpn:{s}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum Item {
    Part(PartKey),
    /// Sub-assembly: another BOM file, project-relative.
    Bom(String),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Line {
    pub item: Item,
    pub qty: f64,
    /// Empty = every variant.
    pub variants: Vec<String>,
    pub refs: Option<String>,
    /// 1-based source line.
    pub line: usize,
}

fn re_ref() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"@(part-sku|bom)\(\s*([^),]+?)\s*(?:,\s*(\d+(?:\.\d+)?)\s*)?\)(?:\s*[x×*]\s*(\d+(?:\.\d+)?)\b)?").expect("static")
    })
}

fn re_variant() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\[variants?:\s*([A-Za-z0-9_, -]+)\]").expect("static"))
}

fn variants_of(text: &str) -> Vec<String> {
    re_variant()
        .captures_iter(text)
        .flat_map(|c| c[1].split([',', ' ']).map(|v| v.trim().to_lowercase()).filter(|v| !v.is_empty()).collect::<Vec<_>>())
        .collect()
}

/// All `@part-sku(...)` references in a note (used for hover cards too).
pub fn parse_markdown(text: &str) -> Result<Vec<Line>, String> {
    let mut out = Vec::new();
    let mut fence: Option<String> = None;
    for (i, raw) in text.lines().enumerate() {
        let t = raw.trim_start();
        if let Some(f) = &fence {
            if t.starts_with(f.as_str()) {
                fence = None;
            }
            continue;
        }
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = Some(t[..3].to_string());
            continue;
        }
        let variants = variants_of(raw);
        for c in re_ref().captures_iter(raw) {
            let id = c[2].trim().to_string();
            let qty: f64 = match (c.get(3), c.get(4)) {
                (Some(_), Some(_)) => return Err(format!("line {}: give the quantity once, not both inside and after the reference", i + 1)),
                (Some(a), None) | (None, Some(a)) => a.as_str().parse().map_err(|_| format!("line {}: bad quantity", i + 1))?,
                (None, None) => 1.0,
            };
            if !(qty > 0.0) {
                return Err(format!("line {}: quantity must be positive", i + 1));
            }
            let item = if &c[1] == "bom" { Item::Bom(id) } else { Item::Part(PartKey::Sku(id)) };
            out.push(Line { item, qty, variants: variants.clone(), refs: None, line: i + 1 });
        }
    }
    Ok(out)
}

pub fn parse_csv(text: &str) -> Result<Vec<Line>, String> {
    let mut rdr = csv::ReaderBuilder::new().flexible(true).trim(csv::Trim::All).from_reader(text.as_bytes());
    let headers: Vec<String> = rdr.headers().map_err(|e| e.to_string())?.iter().map(|h| h.to_lowercase()).collect();
    let col = |names: &[&str]| headers.iter().position(|h| names.contains(&h.as_str()));
    let sku = col(&["sku", "part", "part number", "internal pn"]);
    let mpn = col(&["mpn", "manufacturer part number", "mfr pn", "mfr. no"]);
    let qty = col(&["qty", "quantity", "count"]).ok_or("the CSV needs a qty column")?;
    if sku.is_none() && mpn.is_none() {
        return Err("the CSV needs a sku or mpn column".into());
    }
    let var = col(&["variant", "variants"]);
    let refs = col(&["ref", "refs", "reference", "designator", "designators"]);
    let mut out = Vec::new();
    for (i, rec) in rdr.records().enumerate() {
        let rec = rec.map_err(|e| e.to_string())?;
        let line = i + 2;
        let get = |c: Option<usize>| c.and_then(|c| rec.get(c)).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let item = match (get(sku), get(mpn)) {
            (Some(s), _) if s.to_lowercase().starts_with("bom:") => Item::Bom(s[4..].trim().to_string()),
            (Some(s), _) => Item::Part(PartKey::Sku(s)),
            (None, Some(m)) => Item::Part(PartKey::Mpn(m)),
            (None, None) if rec.iter().all(|f| f.trim().is_empty()) => continue, // blank row
            (None, None) => return Err(format!("line {line}: no sku or mpn")),
        };
        let q: f64 = get(Some(qty)).ok_or(format!("line {line}: missing qty"))?.parse().map_err(|_| format!("line {line}: qty is not a number"))?;
        if !(q > 0.0) {
            return Err(format!("line {line}: qty must be positive"));
        }
        let variants = get(var).map(|v| v.split([',', ' ']).map(|x| x.trim().to_lowercase()).filter(|x| !x.is_empty()).collect()).unwrap_or_default();
        out.push(Line { item, qty: q, variants, refs: get(refs), line });
    }
    Ok(out)
}

pub fn parse(path: &str, text: &str) -> Result<Vec<Line>, String> {
    if path.to_lowercase().ends_with(".csv") {
        parse_csv(text)
    } else {
        parse_markdown(text)
    }
}

/// A flattened BOM: quantity per finished unit for each part.
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct Flat {
    pub lines: BTreeMap<PartKey, f64>,
    /// Where each part came from (`file:line`), for the UI.
    pub sources: BTreeMap<PartKey, Vec<String>>,
}

const MAX_DEPTH: usize = 16;

/// Resolve `child` relative to the directory of `parent` unless it is project-absolute (`/x`).
pub fn join(parent: &str, child: &str) -> String {
    let child = child.trim();
    let base: Vec<&str> = if let Some(abs) = child.strip_prefix('/') {
        return normalize(abs);
    } else {
        parent.rsplit_once('/').map(|(d, _)| d.split('/').collect()).unwrap_or_default()
    };
    normalize(&[base.join("/"), child.to_string()].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join("/"))
}

fn normalize(p: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for s in p.split('/') {
        match s {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            x => out.push(x),
        }
    }
    out.join("/")
}

/// Expand a BOM for one variant (`None` = only untagged lines).
/// `load` reads a project-relative file.
pub fn expand(path: &str, variant: Option<&str>, load: &dyn Fn(&str) -> Result<String, String>) -> Result<Flat, String> {
    let mut flat = Flat::default();
    let variant = variant.map(|v| v.trim().to_lowercase()).filter(|v| !v.is_empty());
    walk(path, 1.0, variant.as_deref(), load, &mut vec![], &mut flat)?;
    Ok(flat)
}

fn walk(path: &str, mult: f64, variant: Option<&str>, load: &dyn Fn(&str) -> Result<String, String>, stack: &mut Vec<String>, flat: &mut Flat) -> Result<(), String> {
    if stack.contains(&path.to_string()) {
        return Err(format!("sub-assembly cycle: {} -> {path}", stack.join(" -> ")));
    }
    if stack.len() >= MAX_DEPTH {
        return Err(format!("sub-assemblies nested deeper than {MAX_DEPTH}"));
    }
    let text = load(path)?;
    let lines = parse(path, &text).map_err(|e| format!("{path}: {e}"))?;
    stack.push(path.to_string());
    for l in lines {
        if !l.variants.is_empty() && !variant.is_some_and(|v| l.variants.iter().any(|x| x == v)) {
            continue;
        }
        match &l.item {
            Item::Part(k) => {
                *flat.lines.entry(k.clone()).or_insert(0.0) += l.qty * mult;
                flat.sources.entry(k.clone()).or_default().push(format!("{path}:{}", l.line));
            }
            Item::Bom(child) => walk(&join(path, child), mult * l.qty, variant, load, stack, flat)?,
        }
    }
    stack.pop();
    Ok(())
}

/// Variant names used anywhere in a BOM tree.
pub fn variants(path: &str, load: &dyn Fn(&str) -> Result<String, String>) -> Result<Vec<String>, String> {
    let mut seen = std::collections::BTreeSet::new();
    let mut todo = vec![path.to_string()];
    let mut visited = std::collections::HashSet::new();
    while let Some(p) = todo.pop() {
        if !visited.insert(p.clone()) || visited.len() > 256 {
            continue;
        }
        for l in parse(&p, &load(&p)?)? {
            seen.extend(l.variants.iter().cloned());
            if let Item::Bom(c) = &l.item {
                todo.push(join(&p, c));
            }
        }
    }
    Ok(seen.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn loader(files: &[(&str, &str)]) -> impl Fn(&str) -> Result<String, String> {
        let m: HashMap<String, String> = files.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        move |p: &str| m.get(p).cloned().ok_or(format!("{p}: not found"))
    }

    #[test]
    fn markdown_references() {
        let md = "# Rover\n- @part-sku(R-10K) x4 R1-R4\n- @part-sku(U1, 2)\n- @part-sku(GPS)×1 [variant:pro]\n```\n@part-sku(IGNORED) x9\n```\nText @part-sku(R-10K)*2 again\n";
        let l = parse_markdown(md).unwrap();
        assert_eq!(l.len(), 4);
        assert_eq!((l[0].qty, l[1].qty, l[3].qty), (4.0, 2.0, 2.0));
        assert_eq!(l[2].variants, vec!["pro"]);
        assert_eq!(l[0].line, 2);
        assert!(parse_markdown("@part-sku(A, 2) x3").is_err());
    }

    #[test]
    fn csv_lines() {
        let l = parse_csv("Ref,SKU,Qty,Variant\nR1,R-10K,4,\nU2,bom:sub.csv,2,pro lite\n,,,\nU3,,1,\n").unwrap_err();
        assert!(l.contains("line 5"), "{l}");
        let l = parse_csv("mpn,qty\nNE555P,2\n").unwrap();
        assert_eq!(l[0].item, Item::Part(PartKey::Mpn("NE555P".into())));
        let l = parse_csv("Ref,SKU,Qty,Variant\nR1,R-10K,4,\nU2,bom:sub.csv,2,\"pro, lite\"\n").unwrap();
        assert_eq!(l[1].item, Item::Bom("sub.csv".into()));
        assert_eq!(l[1].variants, vec!["pro", "lite"]);
        assert!(parse_csv("sku\nA\n").is_err());
    }

    #[test]
    fn expansion_with_subassemblies_and_variants() {
        let load = loader(&[
            ("bom/main.md", "- @part-sku(U1)\n- @bom(gantry.md) x2\n- @part-sku(LTE) [variant:pro]\n- @part-sku(SCREW) x4\n"),
            ("bom/gantry.md", "- @part-sku(SCREW) x8\n- @bom(/parts/motor.csv)\n"),
            ("parts/motor.csv", "sku,qty\nMOTOR,1\n"),
        ]);
        let f = expand("bom/main.md", None, &load).unwrap();
        assert_eq!(f.lines[&PartKey::Sku("SCREW".into())], 20.0);
        assert_eq!(f.lines[&PartKey::Sku("MOTOR".into())], 2.0);
        assert!(!f.lines.contains_key(&PartKey::Sku("LTE".into())));
        let pro = expand("bom/main.md", Some("Pro"), &load).unwrap();
        assert_eq!(pro.lines[&PartKey::Sku("LTE".into())], 1.0);
        assert_eq!(f.sources[&PartKey::Sku("SCREW".into())].len(), 2);
        assert_eq!(variants("bom/main.md", &load).unwrap(), vec!["pro"]);
    }

    #[test]
    fn cycles_and_paths() {
        let load = loader(&[("a.md", "@bom(b.md)"), ("b.md", "@bom(a.md)")]);
        assert!(expand("a.md", None, &load).unwrap_err().contains("cycle"));
        assert_eq!(join("bom/main.md", "../x/y.md"), "x/y.md");
        assert_eq!(join("main.md", "sub.md"), "sub.md");
        assert_eq!(join("a/b/c.md", "/top.csv"), "top.csv");
        assert!(expand("missing.md", None, &load).is_err());
    }
}
