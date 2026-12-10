//! What the question is about, from keyword and extension tables.

use crate::text;
use crate::Focus;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Intent {
    Code,
    Cad,
    Notes,
    Electronics,
    Build,
    Inventory,
    Git,
    Web,
    General,
}

/// Fixed order; earlier wins a tie.
const ORDER: [Intent; 8] =
    [Intent::Code, Intent::Cad, Intent::Notes, Intent::Electronics, Intent::Build, Intent::Inventory, Intent::Git, Intent::Web];

/// (intent, weight, words). Hardware words count a little for both code and electronics.
const KEYWORDS: &[(Intent, f32, &[&str])] = &[
    (Intent::Code, 2.0, &["function", "code", "firmware", "sketch", "loop", "setup", "variable", "class", "library", "refactor", "interrupt", "callback", "struct", "method", "bug", "crash", "jitter", "debounce", "millis", "delay", "ino", "cpp", "python", "rust", "script"]),
    (Intent::Code, 1.0, &["servo", "motor", "led", "sensor", "pwm", "i2c", "spi", "uart", "serial", "wifi", "mqtt", "ble", "display", "button", "timer"]),
    (Intent::Cad, 2.0, &["scad", "openscad", "cad", "model", "print", "printed", "printer", "3d", "enclosure", "lid", "box", "case", "housing", "mm", "wall", "thickness", "thick", "thicker", "hole", "fillet", "chamfer", "mount", "bracket", "stl", "taller", "tall", "wider", "wide", "height", "width", "diameter", "radius", "extrude", "tolerance", "clearance", "standoff"]),
    (Intent::Notes, 2.0, &["note", "notes", "todo", "task", "tasks", "summary", "summarise", "summarize", "journal", "daily", "idea", "plan", "log", "document", "meeting", "wrote", "remaining", "decision"]),
    (Intent::Electronics, 2.0, &["pin", "pins", "gpio", "pinout", "wiring", "wired", "schematic", "pcb", "kicad", "resistor", "capacitor", "voltage", "current", "circuit", "footprint", "trace", "solder", "pullup", "ohm", "connector", "ground", "gnd", "vcc", "mosfet", "netlist"]),
    (Intent::Electronics, 1.0, &["servo", "motor", "led", "sensor", "pwm", "i2c", "spi", "uart", "battery", "power", "display", "button", "relay"]),
    (Intent::Build, 2.0, &["build", "compile", "compiler", "upload", "flash", "linker", "platformio", "pio", "toolchain", "board", "port", "monitor", "dependency", "dependencies", "cmake", "makefile", "undefined", "framework", "env", "partition"]),
    (Intent::Inventory, 2.0, &["inventory", "stock", "parts", "bom", "order", "buy", "quantity", "supplier", "bin", "components", "spare", "datasheet"]),
    (Intent::Inventory, 1.0, &["resistor", "resistors", "capacitor", "capacitors", "led", "leds", "screw", "screws", "header", "headers", "module"]),
    (Intent::Git, 2.0, &["git", "commit", "committed", "diff", "branch", "changed", "changes", "revert", "merge", "history", "push", "pull", "stash", "rebase"]),
    (Intent::Web, 2.0, &["search", "web", "online", "google", "internet", "latest", "download", "url", "website", "lookup", "news"]),
];

fn table() -> &'static HashMap<String, Vec<(Intent, f32)>> {
    static T: OnceLock<HashMap<String, Vec<(Intent, f32)>>> = OnceLock::new();
    T.get_or_init(|| {
        let mut m: HashMap<String, Vec<(Intent, f32)>> = HashMap::new();
        for (intent, w, words) in KEYWORDS {
            for word in *words {
                let e = m.entry(text::stemmed(word)).or_default();
                if !e.iter().any(|(i, _)| i == intent) {
                    e.push((*intent, *w));
                }
            }
        }
        m
    })
}

pub(crate) fn ext_of(rel: &str) -> &str {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    match name.rfind('.') {
        Some(i) if i > 0 => &name[i + 1..],
        _ => "",
    }
}

pub(crate) fn file_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

fn is_code_ext(ext: &str) -> bool {
    matches!(ext, "c" | "cpp" | "cc" | "cxx" | "h" | "hpp" | "hh" | "ino" | "rs" | "py" | "js" | "ts" | "jsx" | "tsx" | "mjs" | "go" | "java" | "lua" | "sh" | "svelte" | "vue" | "s" | "asm")
}

/// The intent a file belongs to, if its name says so.
pub(crate) fn intent_of_file(rel: &str) -> Option<Intent> {
    let lower = rel.to_ascii_lowercase();
    let name = file_name(&lower);
    let ext = ext_of(&lower);
    if ext == "scad" {
        Some(Intent::Cad)
    } else if ext.starts_with("kicad_") || matches!(ext, "sch" | "net") {
        Some(Intent::Electronics)
    } else if matches!(name, "platformio.ini" | "cmakelists.txt" | "makefile" | "cargo.toml" | "package.json" | "sdkconfig" | "partitions.csv") {
        Some(Intent::Build)
    } else if matches!(ext, "md" | "markdown" | "txt") {
        Some(Intent::Notes)
    } else if is_code_ext(ext) {
        Some(Intent::Code)
    } else {
        None
    }
}

/// How well a file suits an intent, 0..1. Used as a ranking boost.
pub(crate) fn file_affinity(intent: Intent, rel: &str) -> f32 {
    let lower = rel.to_ascii_lowercase();
    let name = file_name(&lower);
    let ext = ext_of(&lower);
    let code = is_code_ext(ext);
    let md = matches!(ext, "md" | "markdown" | "txt");
    let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
    match intent {
        Intent::Cad => if ext == "scad" { 1.0 } else if md && has(&["cad", "print", "enclosure"]) { 0.4 } else { 0.0 },
        Intent::Code => if code { if lower.starts_with("src/") || lower.contains("/src/") { 1.0 } else { 0.8 } } else { 0.0 },
        Intent::Notes => if md { 1.0 } else { 0.0 },
        Intent::Electronics => {
            if ext.starts_with("kicad_") || has(&["bom", "wiring", "pinout", "schematic", "pins"]) { 1.0 }
            else if matches!(ext, "h" | "hpp" | "ino") { 0.6 }
            else if code { 0.4 }
            else if md { 0.3 }
            else { 0.0 }
        }
        Intent::Build => {
            if matches!(name, "platformio.ini" | "cmakelists.txt" | "makefile" | "cargo.toml" | "package.json" | "sdkconfig") { 1.0 }
            else if matches!(ext, "ini" | "toml" | "cmake" | "yml" | "yaml" | "ld") { 0.6 }
            else if code { 0.3 }
            else { 0.0 }
        }
        Intent::Inventory => if has(&["inventory", "bom", "parts", "stock"]) { 1.0 } else if ext == "csv" { 0.5 } else { 0.0 },
        Intent::Git | Intent::Web | Intent::General => 0.0,
    }
}

fn score(query: &str) -> [f32; 8] {
    let mut s = [0f32; 8];
    let t = table();
    let mut seen: Vec<String> = Vec::new();
    // Include stop-words here too: none of the keywords are stop-words.
    text::for_terms(query, |raw, st| {
        if seen.iter().any(|x| x == st) {
            return;
        }
        seen.push(st.to_string());
        if let Some(hits) = t.get(st) {
            for (intent, w) in hits {
                s[ORDER.iter().position(|i| i == intent).unwrap()] += w;
            }
        }
        // "2mm", "0.4mm": a dimension means CAD.
        if raw.len() > 2 && raw.ends_with("mm") && raw[..raw.len() - 2].bytes().all(|b| b.is_ascii_digit()) {
            s[1] += 2.0;
        }
    });
    let lower = query.to_lowercase();
    if wants_tasks(&lower) {
        s[2] += 3.0;
    }
    if lower.contains("look up") || lower.contains("http://") || lower.contains("https://") {
        s[7] += 2.0;
    }
    s
}

/// True when the question is about open tasks ("what's left to do").
pub(crate) fn wants_tasks(lower_query: &str) -> bool {
    const PHRASES: &[&str] = &["left to do", "to do", "todo", "to-do", "next step", "what's next", "whats next", "what is next", "remaining", "open task", "task list", "tasks", "unfinished", "still need"];
    PHRASES.iter().any(|p| lower_query.contains(p))
}

/// Classify a question. The focused file decides when the words do not.
pub fn classify(query: &str, focus: Option<&Focus>) -> Intent {
    let mut s = score(query);
    if let Some(i) = focus.and_then(|f| intent_of_file(&f.path)) {
        s[ORDER.iter().position(|x| *x == i).unwrap()] += 1.5;
    }
    let mut best = (0.0f32, Intent::General);
    for (i, v) in s.iter().enumerate() {
        if *v > best.0 {
            best = (*v, ORDER[i]);
        }
    }
    best.1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn focus(path: &str) -> Focus {
        Focus { path: path.into(), ..Default::default() }
    }

    #[test]
    fn classifies_realistic_queries() {
        for (q, want) in [
            ("why does the servo jitter", Intent::Code),
            ("make the lid 2mm taller", Intent::Cad),
            ("what's left to do", Intent::Notes),
            ("which pin is the LED on", Intent::Electronics),
            ("upload fails with undefined reference", Intent::Build),
            ("do we have enough resistors in stock", Intent::Inventory),
            ("what changed since the last commit", Intent::Git),
            ("search the web for the latest esp32 core", Intent::Web),
            ("hello there", Intent::General),
        ] {
            assert_eq!(classify(q, None), want, "{q}");
        }
    }

    #[test]
    fn focus_breaks_ties() {
        assert_eq!(classify("now make it taller", Some(&focus("cad/enclosure.scad"))), Intent::Cad);
        assert_eq!(classify("explain this", Some(&focus("src/main.cpp"))), Intent::Code);
        assert_eq!(classify("explain this", Some(&focus("notes/log.md"))), Intent::Notes);
        assert_eq!(classify("explain this", Some(&focus("hw/board.kicad_sch"))), Intent::Electronics);
        assert_eq!(classify("explain this", Some(&focus("platformio.ini"))), Intent::Build);
    }
}
