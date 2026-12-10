//! The Library column (ADR 0029): pull ready-made pieces into a project.
//!
//! - [`scad`]: every public module and function in the installed OpenSCAD
//!   libraries, plus hand-picked featured parts with working code.
//! - [`snippets`]: maker code snippets (Arduino/ESP32, MicroPython, Python, OpenSCAD).
//! - [`pio`]: PlatformIO registry search and `lib_deps` editing.
//! - [`notes`]: Obsidian-style note templates, daily notes, note systems and tags.

pub mod notes;
pub mod pio;
pub mod scad;
pub mod snippets;

/// One entry of the embedded catalogs: `=== id`, `key: value` lines, `---`, then the body.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Block {
    pub id: String,
    pub fields: Vec<(String, String)>,
    pub body: String,
}

impl Block {
    pub fn get(&self, k: &str) -> String {
        self.fields.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone()).unwrap_or_default()
    }
    pub fn all(&self, k: &str) -> Vec<String> {
        self.fields.iter().filter(|(key, _)| key == k).map(|(_, v)| v.clone()).collect()
    }
    pub fn list(&self, k: &str) -> Vec<String> {
        self.get(k).split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
    }
}

pub(crate) fn blocks(text: &str) -> Vec<Block> {
    let mut out = Vec::new();
    for chunk in text.split("\n=== ").map(|c| c.trim_start_matches("=== ")) {
        let chunk = chunk.trim_matches('\n');
        if chunk.is_empty() {
            continue;
        }
        let (head, body) = chunk.split_once("\n---\n").unwrap_or((chunk, ""));
        let mut lines = head.lines();
        let id = lines.next().unwrap_or_default().trim().to_string();
        let fields = lines.filter_map(|l| l.split_once(": ").map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))).collect();
        out.push(Block { id, fields, body: body.trim_end().to_string() + "\n" });
    }
    out
}

/// Case-insensitive match of every word of `q`; higher is better, 0 = no match.
pub(crate) fn score(q: &str, name: &str, hay: &str) -> u32 {
    let q = q.trim().to_lowercase();
    if q.is_empty() {
        return 1;
    }
    let name = name.to_lowercase();
    let hay = hay.to_lowercase();
    let mut s = 0;
    for w in q.split_whitespace() {
        s += if name == w {
            100
        } else if name.starts_with(w) {
            60
        } else if name.contains(w) {
            40
        } else if hay.contains(w) {
            10
        } else {
            return 0;
        };
    }
    s
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_blocks_and_scores() {
        let b = super::blocks("=== a\ntitle: A\ninclude: x\ninclude: y\n---\nbody 1\n\n=== b\ntitle: B\n---\nline\n");
        assert_eq!(b.len(), 2);
        assert_eq!(b[0].id, "a");
        assert_eq!(b[0].all("include"), vec!["x", "y"]);
        assert_eq!(b[0].body, "body 1\n");
        assert_eq!(b[1].get("title"), "B");
        assert!(super::score("screw", "screw", "") > super::score("screw", "screw_head", ""));
        assert_eq!(super::score("gear m3", "spur_gear", "gears.scad"), 0);
        assert!(super::score("gear spur", "spur_gear", "gears") > 0);
    }
}
