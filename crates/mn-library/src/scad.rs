//! OpenSCAD parts: an index of the installed libraries and the featured parts.

use crate::{blocks, score};
use mn_cad::symbols::{self, Kind};
use serde::Serialize;
use std::path::Path;

/// How a library is pulled into a model.
pub struct LibStyle {
    pub dir: &'static str,
    /// `include` (variables needed, e.g. part constants) or `use`.
    pub include: bool,
    /// Lines every model needs before any of the library's files.
    pub prelude: &'static [&'static str],
}

pub const STYLES: &[LibStyle] = &[
    LibStyle { dir: "NopSCADlib", include: true, prelude: &["include <NopSCADlib/core.scad>"] },
    LibStyle { dir: "BOSL2", include: true, prelude: &["include <BOSL2/std.scad>"] },
    LibStyle { dir: "MCAD", include: true, prelude: &[] },
];

fn style(dir: &str) -> Option<&'static LibStyle> {
    STYLES.iter().find(|s| s.dir == dir)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Part {
    /// Library folder name (`BOSL2`).
    pub lib: String,
    /// File inside the library (`gears.scad`).
    pub file: String,
    pub name: String,
    pub kind: String,
    pub params: String,
    pub doc: String,
    pub line: u32,
    /// Lines to put at the top of a model (prelude, then the file).
    pub includes: Vec<String>,
    /// A call to insert: required parameters as `name = undef`.
    pub call: String,
}

const SKIP_DIRS: &[&str] = &[".git", "test", "tests", "examples", "example", "docs", "doc", "images", "scripts", "node_modules", "tutorials", "demos"];
const MAX_FILES: usize = 1500;

/// The call to insert for a module/function: required parameters spelled out as `undef`.
pub fn call_for(name: &str, kind: &str, params: &str) -> String {
    let mut req = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    for c in params.chars() {
        match c {
            '(' | '[' | '{' => {
                depth += 1;
                cur.push(c);
            }
            ')' | ']' | '}' => {
                depth -= 1;
                cur.push(c);
            }
            ',' if depth == 0 => {
                req.push(std::mem::take(&mut cur));
            }
            c => cur.push(c),
        }
    }
    req.push(cur);
    let required: Vec<String> = req
        .iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty() && !p.contains('=') && *p != "...")
        .filter(|p| p.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$'))
        .map(|p| format!("{p} = undef"))
        .collect();
    let call = format!("{name}({})", required.join(", "));
    if kind == "function" {
        format!("echo({call});")
    } else {
        format!("{call};")
    }
}

/// BOSL2-style docs ("Module: x() Synopsis: … Usage: x(a); …"): the synopsis, or the description.
fn clean_doc(d: &str) -> String {
    const MARKERS: &[&str] = &["SynTags:", "Topics:", "See Also:", "Usage:", "Description:", "Arguments:", "Example", "Synopsis:", "Module:", "Function:", "Function&Module:"];
    for start in ["Synopsis:", "Description:"] {
        if let Some(i) = d.find(start) {
            let rest = &d[i + start.len()..];
            let end = MARKERS.iter().filter_map(|m| rest.find(m)).min().unwrap_or(rest.len());
            return rest[..end].trim().to_string();
        }
    }
    d.to_string()
}

/// A call from a BOSL2-style `Usage:` line: `x(size, [anchor=])` → `x(size = undef)`.
fn call_from_usage(name: &str, kind: &str, doc: &str) -> Option<String> {
    let after = &doc[doc.find("Usage:")?..];
    let start = after.find(&format!("{name}("))? + name.len() + 1;
    let mut depth = 1;
    let mut end = None;
    for (i, c) in after[start..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(start + i);
                    break;
                }
            }
            _ => {}
        }
    }
    let inner = &after[start..end?];
    // Drop optional [ … ] groups.
    let mut plain = String::new();
    let mut sq = 0;
    for c in inner.chars() {
        match c {
            '[' => sq += 1,
            ']' => sq -= 1,
            c if sq == 0 => plain.push(c),
            _ => {}
        }
    }
    let args: Vec<String> = plain
        .split(',')
        .map(str::trim)
        .filter(|a| !a.is_empty() && *a != "..." && !a.contains('"'))
        .take(4)
        .map(|a| match a.split_once('=') {
            Some((k, v)) if v.trim().is_empty() => format!("{} = undef", k.trim()),
            Some(_) => a.to_string(),
            None if a.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$') => format!("{a} = undef"),
            None => a.to_string(),
        })
        .collect();
    let call = format!("{name}({})", args.join(", "));
    Some(if kind == "function" { format!("echo({call});") } else { format!("{call};") })
}

/// NopSCADlib part constants (`ArduinoUno3 = ["ArduinoUno3", "Arduino Uno R3", …]`) and the call that draws them.
fn nop_part(file: &str, sym: &symbols::Symbol) -> Option<(String, String)> {
    let stem = file.strip_prefix("vitamins/")?.strip_suffix(".scad")?;
    let value = sym.value.as_deref()?.trim();
    if !value.starts_with("[\"") || !stem.ends_with('s') {
        return None;
    }
    const COLOURS: &[&str] = &["black", "blue", "silver", "grey", "gray", "white", "red", "green", "yellow", "brass", "steel", "gold", "orange"];
    let quoted: Vec<&str> = value.split('"').skip(1).step_by(2).map(str::trim).collect();
    let kind = stem.trim_end_matches('s').replace('_', " ");
    let label = match quoted.iter().find(|q| !q.is_empty() && **q != sym.name && !COLOURS.contains(&q.to_ascii_lowercase().as_str())) {
        Some(q) if q.len() <= 5 => format!("{q} {kind}"),
        // An identifier-like label ("M3_grub"): words, plus what kind of part it is.
        Some(q) if q.contains('_') && !q.contains(' ') => format!("{} {kind}", q.replace('_', " ")),
        Some(q) => q.to_string(),
        None => format!("{} {kind}", sym.name),
    };
    let call = match stem {
        "screws" => format!("screw({}, 10);", sym.name),
        "stepper_motors" => format!("NEMA({});", sym.name),
        "ball_bearings" => format!("ball_bearing({});", sym.name),
        "pcbs" => format!("pcb({});", sym.name),
        "batteries" => format!("battery({});", sym.name),
        other => format!("{}({});", other.trim_end_matches('s'), sym.name),
    };
    Some((label, call))
}

/// Doc for a symbol: the comment above it, or NopSCADlib's trailing `//!` on its line.
fn doc_for(sym: &symbols::Symbol, lines: &[&str]) -> String {
    let mut d = sym.doc.trim().to_string();
    if d.is_empty() {
        if let Some(l) = lines.get(sym.line.saturating_sub(1) as usize) {
            if let Some(i) = l.find("//!") {
                d = l[i + 3..].trim().to_string();
            } else if let Some(i) = l.find("//") {
                d = l[i + 2..].trim().to_string();
            }
        }
    }
    let d: String = d.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
    d.chars().take(400).collect()
}

/// Index one library folder (named `lib`, inside a library search directory).
pub fn index_library(lib_root: &Path) -> Vec<Part> {
    let lib = lib_root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let st = style(&lib);
    let mut out = Vec::new();
    let mut files = 0;
    let mut it = walkdir::WalkDir::new(lib_root).follow_links(false).into_iter();
    while let Some(Ok(e)) = it.next() {
        let name = e.file_name().to_string_lossy().to_lowercase();
        if e.file_type().is_dir() {
            if e.depth() > 0 && (SKIP_DIRS.contains(&name.as_str()) || name.starts_with('.')) {
                it.skip_current_dir();
            }
            continue;
        }
        if !name.ends_with(".scad") || name.contains("test") || name.contains("example") || name.contains("demo") {
            continue;
        }
        files += 1;
        if files > MAX_FILES {
            break;
        }
        let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
        let rel = e.path().strip_prefix(lib_root).unwrap_or(e.path()).to_string_lossy().replace('\\', "/");
        let lines: Vec<&str> = text.lines().collect();
        let parsed = symbols::parse(&text);
        for s in parsed.symbols {
            if s.name.starts_with('_') {
                continue;
            }
            let mut includes: Vec<String> = st.map(|x| x.prelude.iter().map(|p| p.to_string()).collect()).unwrap_or_default();
            let line = format!("{} <{lib}/{rel}>", if st.is_some_and(|x| x.include) { "include" } else { "use" });
            if !includes.iter().any(|i| i.ends_with(&format!("<{lib}/{rel}>"))) {
                includes.push(line);
            }
            let kind = match s.kind {
                Kind::Module => "module",
                Kind::Function => "function",
                Kind::Variable => {
                    if lib == "NopSCADlib" {
                        if let Some((label, call)) = nop_part(&rel, &s) {
                            out.push(Part { lib: lib.clone(), file: rel.clone(), name: s.name.clone(), kind: "part".into(), params: String::new(), doc: label, line: s.line, includes, call });
                        }
                    }
                    continue;
                }
            };
            let params = s.params.clone().unwrap_or_default();
            let raw_doc = doc_for(&s, &lines);
            let call = call_from_usage(&s.name, kind, &raw_doc).unwrap_or_else(|| call_for(&s.name, kind, &params));
            out.push(Part { call, lib: lib.clone(), file: rel.clone(), name: s.name.clone(), kind: kind.into(), params, doc: clean_doc(&raw_doc).chars().take(300).collect(), line: s.line, includes });
        }
    }
    out.sort_by(|a, b| a.file.cmp(&b.file).then(a.line.cmp(&b.line)));
    out
}

/// Best matches for `q`, at most `limit`.
pub fn search<'a>(parts: &'a [Part], q: &str, lib: Option<&str>, limit: usize) -> Vec<&'a Part> {
    let mut v: Vec<(u32, &Part)> = parts
        .iter()
        .filter(|p| lib.is_none_or(|l| l.is_empty() || p.lib == l))
        .filter_map(|p| {
            let s = score(q, &p.name, &format!("{} {} {}", p.doc, p.file, p.lib));
            (s > 0).then_some((s + match p.kind.as_str() { "part" => 30, "module" => 25, _ => 0 }, p))
        })
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.name.len().cmp(&b.1.name.len())).then(a.1.name.cmp(&b.1.name)));
    v.into_iter().take(limit).map(|(_, p)| p).collect()
}

/// Part catalogs (categories) for browsing; first match wins, else "Other".
/// Matched on the lowercased file name (not its folders) and part name. Hard-coded on purpose.
pub const CATEGORIES: &[(&str, &[&str])] = &[
    ("Fasteners", &["screw", "nut", "washer", "bolt", "insert", "rivet", "standoff", "spacer", "thread"]),
    ("Bearings & motion", &["bearing", "linear_rail", "rail", "rod", "pulley", "belt", "lead_screw", "leadscrew", "carriage", "bushing", "coupling", "shaft"]),
    ("Motors", &["motor", "stepper", "nema", "servo", "fan", "pump"]),
    ("Electronics", &["pcb", "esp", "arduino", "display", "led", "button", "switch", "connector", "jack", "usb", "battery", "relay", "sensor", "psu", "wire", "terminal", "header", "buzzer", "speaker", "microswitch"]),
    ("Gears", &["gear", "rack", "worm", "sprocket"]),
    ("Frame & extrusion", &["extrusion", "profile", "bracket", "corner", "sheet", "panel", "tube", "frame"]),
    ("Enclosures", &["box", "enclosure", "case", "lid", "hinge", "foot", "feet", "handle", "clip"]),
    ("Shapes", &["shape", "cuboid", "cyl", "sphere", "prism", "round", "chamfer", "fillet", "polygon", "path", "region", "torus", "wedge"]),
];

/// The catalog a part belongs to.
pub fn category(p: &Part) -> &'static str {
    let file = p.file.rsplit('/').next().unwrap_or(&p.file).to_lowercase();
    let name = p.name.to_lowercase();
    // File name first: it is the library author's own grouping.
    for (cat, keys) in CATEGORIES {
        if keys.iter().any(|k| file.contains(k)) {
            return cat;
        }
    }
    for (cat, keys) in CATEGORIES {
        if keys.iter().any(|k| name.contains(k)) {
            return cat;
        }
    }
    "Other"
}

/// Parts per catalog, in `CATEGORIES` order with "Other" last (zero counts kept).
pub fn category_counts(parts: &[Part]) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = CATEGORIES.iter().map(|(c, _)| (c.to_string(), 0)).chain(std::iter::once(("Other".to_string(), 0))).collect();
    for p in parts {
        let c = category(p);
        if let Some(e) = out.iter_mut().find(|(n, _)| n == c) {
            e.1 += 1;
        }
    }
    out
}

/// `search` limited to one catalog (or any, with `None`/empty).
pub fn search_in<'a>(parts: &'a [Part], q: &str, lib: Option<&str>, cat: Option<&str>, limit: usize) -> Vec<&'a Part> {
    match cat.filter(|c| !c.is_empty()) {
        None => search(parts, q, lib, limit),
        Some(c) => {
            let mut hits = search(parts, q, lib, usize::MAX);
            hits.retain(|p| category(p) == c);
            hits.truncate(limit);
            hits
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Featured {
    pub id: String,
    /// Catalog id (`bosl2`), as in the CAD column's library list.
    pub lib: String,
    pub title: String,
    pub tags: Vec<String>,
    pub about: String,
    pub needs: String,
    pub includes: Vec<String>,
    pub code: String,
}

pub fn featured() -> Vec<Featured> {
    blocks(include_str!("../data/featured-scad.txt"))
        .into_iter()
        .map(|b| Featured { lib: b.get("lib"), title: b.get("title"), tags: b.list("tags"), about: b.get("about"), needs: b.get("needs"), includes: b.all("include"), code: b.body.clone(), id: b.id })
        .collect()
}

pub fn search_featured<'a>(all: &'a [Featured], q: &str) -> Vec<&'a Featured> {
    let mut v: Vec<(u32, &Featured)> = all.iter().filter_map(|f| {
        let s = score(q, &f.title, &format!("{} {} {}", f.tags.join(" "), f.about, f.lib));
        (s > 0).then_some((s, f))
    }).collect();
    v.sort_by_key(|x| std::cmp::Reverse(x.0));
    v.into_iter().map(|(_, f)| f).collect()
}

/// The include lines from `wanted` that `text` does not already have (compared by the `<path>`).
pub fn missing_includes(text: &str, wanted: &[String]) -> Vec<String> {
    let have: Vec<String> = text
        .lines()
        .filter_map(|l| {
            let t = l.trim();
            (t.starts_with("include") || t.starts_with("use")).then(|| t.split_once('<').and_then(|(_, r)| r.split_once('>')).map(|(p, _)| p.trim().to_string()))?
        })
        .collect();
    wanted
        .iter()
        .filter(|w| w.split_once('<').and_then(|(_, r)| r.split_once('>')).map(|(p, _)| p.trim().to_string()).is_none_or(|p| !have.contains(&p)))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_from_file_and_name() {
        let part = |lib: &str, file: &str, name: &str| Part { lib: lib.into(), file: file.into(), name: name.into(), kind: "module".into(), params: String::new(), doc: String::new(), line: 1, includes: vec![], call: String::new() };
        assert_eq!(category(&part("NopSCADlib", "vitamins/screws.scad", "screw")), "Fasteners");
        assert_eq!(category(&part("NopSCADlib", "vitamins/nuts.scad", "nut")), "Fasteners");
        assert_eq!(category(&part("NopSCADlib", "vitamins/ball_bearings.scad", "ball_bearing")), "Bearings & motion");
        assert_eq!(category(&part("NopSCADlib", "vitamins/stepper_motors.scad", "NEMA")), "Motors");
        assert_eq!(category(&part("NopSCADlib", "vitamins/pcbs.scad", "pcb")), "Electronics");
        assert_eq!(category(&part("BOSL2", "gears.scad", "spur_gear")), "Gears");
        assert_eq!(category(&part("NopSCADlib", "vitamins/extrusions.scad", "extrusion")), "Frame & extrusion");
        assert_eq!(category(&part("NopSCADlib", "printed/box.scad", "box")), "Enclosures");
        assert_eq!(category(&part("BOSL2", "shapes3d.scad", "cuboid")), "Shapes");
        assert_eq!(category(&part("X", "misc.scad", "thing")), "Other");
        let all = vec![part("NopSCADlib", "vitamins/screws.scad", "screw"), part("BOSL2", "gears.scad", "spur_gear")];
        let hits = search_in(&all, "", None, Some("Gears"), 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "spur_gear");
        let counts = category_counts(&all);
        assert!(counts.iter().any(|(c, n)| c == "Fasteners" && *n == 1));
        assert_eq!(counts.len(), CATEGORIES.len() + 1, "every category listed, plus Other");
    }

    #[test]
    fn featured_parse() {
        let f = featured();
        assert!(f.len() >= 20);
        let s = f.iter().find(|x| x.id == "nop-screw").unwrap();
        assert_eq!(s.includes, vec!["include <NopSCADlib/core.scad>", "include <NopSCADlib/vitamins/screws.scad>"]);
        assert_eq!(s.code, "screw(M3_cap_screw, 12);\n");
        assert!(f.iter().all(|x| !x.title.is_empty() && !x.lib.is_empty() && !x.includes.is_empty() && x.code.trim().len() > 3), "every featured part is complete");
        assert_eq!(search_featured(&f, "bearing")[0].id, "nop-bearing");
        assert!(search_featured(&f, "esp32").iter().any(|x| x.id == "nop-esp32"));
    }

    #[test]
    fn calls_and_includes() {
        assert_eq!(call_for("screw", "module", "type, length, hob_point = 0, nylon = false"), "screw(type = undef, length = undef);");
        assert_eq!(call_for("cuboid", "module", "size, p1, rounding=0, edges=[1,2]"), "cuboid(size = undef, p1 = undef);");
        assert_eq!(call_for("tube", "module", ""), "tube();");
        assert_eq!(call_for("f", "function", "x"), "echo(f(x = undef));");
        let text = "include <BOSL2/std.scad>\nuse <MCAD/x.scad> // y\ncube(1);\n";
        assert_eq!(missing_includes(text, &["include <BOSL2/std.scad>".into(), "include <BOSL2/gears.scad>".into(), "use <MCAD/x.scad>".into()]), vec!["include <BOSL2/gears.scad>".to_string()]);
    }

    #[test]
    fn indexes_a_library_folder() {
        let d = tempfile::tempdir().unwrap();
        let lib = d.path().join("BOSL2");
        std::fs::create_dir_all(lib.join("tests")).unwrap();
        std::fs::write(lib.join("gears.scad"), "// Module: spur_gear()\n// A gear.\nmodule spur_gear(mod, teeth, thickness=5) { }\nmodule _private() {}\nfunction gear_dist(mod, t1, t2) = 1;\nx = 3;\n").unwrap();
        std::fs::write(lib.join("tests/test_gears.scad"), "module test_it() {}\n").unwrap();
        let parts = index_library(&lib);
        assert_eq!(parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["spur_gear", "gear_dist"]);
        let g = &parts[0];
        assert_eq!(g.includes, vec!["include <BOSL2/std.scad>", "include <BOSL2/gears.scad>"]);
        assert_eq!(g.call, "spur_gear(mod = undef, teeth = undef);");
        assert!(g.doc.contains("A gear"));
        let nop = d.path().join("NopSCADlib/vitamins");
        std::fs::create_dir_all(&nop).unwrap();
        std::fs::write(nop.join("nut.scad"), "module nut(type, nyloc = false) { //! Draw specified nut\n}\n").unwrap();
        let n = index_library(&d.path().join("NopSCADlib"));
        assert_eq!(n[0].doc, "Draw specified nut");
        assert_eq!(n[0].includes, vec!["include <NopSCADlib/core.scad>", "include <NopSCADlib/vitamins/nut.scad>"]);
        let other = d.path().join("threads-scad");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("threads.scad"), "module MetricBolt(diameter, length, tolerance=0.4) {}\n").unwrap();
        assert_eq!(index_library(&other)[0].includes, vec!["use <threads-scad/threads.scad>"]);
        std::fs::write(nop.join("pcbs.scad"), "ArduinoUno3 = [\"ArduinoUno3\", \"Arduino Uno R3\", 68.58, 53.34];\n").unwrap();
        let n = index_library(&d.path().join("NopSCADlib"));
        let uno = n.iter().find(|p| p.name == "ArduinoUno3").unwrap();
        assert_eq!((uno.kind.as_str(), uno.doc.as_str(), uno.call.as_str()), ("part", "Arduino Uno R3", "pcb(ArduinoUno3);"));
        assert_eq!(uno.includes, vec!["include <NopSCADlib/core.scad>", "include <NopSCADlib/vitamins/pcbs.scad>"]);
        let bosl = "Module: cuboid() Synopsis: Creates a cube with chamfering and roundings. SynTags: Geom Usage: Standard (Non-Attachable) cuboid(size, [anchor=], [rounding=]); Description: x";
        assert_eq!(call_from_usage("cuboid", "module", bosl).unwrap(), "cuboid(size = undef);");
        assert_eq!(clean_doc(bosl), "Creates a cube with chamfering and roundings.");
        assert_eq!(call_from_usage("spur_gear", "module", "Usage: spur_gear(circ_pitch, teeth, thickness, [shaft_diam=], ...) [ATTACHMENTS];").unwrap(), "spur_gear(circ_pitch = undef, teeth = undef, thickness = undef);");
        let all: Vec<Part> = parts.into_iter().chain(n).collect();
        assert_eq!(search(&all, "arduino uno", None, 5)[0].name, "ArduinoUno3");
        assert_eq!(search(&all, "gear", None, 10)[0].name, "spur_gear");
        assert_eq!(search(&all, "nut", Some("NopSCADlib"), 10).len(), 1);
    }
}
