//! User-code regions: lines between `<user-code id=X>` and `</user-code>`
//! markers (in any comment syntax) are kept from the file on disk when the
//! file is generated again.

use std::collections::BTreeMap;

/// Region id → its lines (without the marker lines), in file order.
pub fn regions(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut cur: Option<(String, String)> = None;
    for line in text.split_inclusive('\n') {
        if let Some(id) = open_id(line) {
            cur = Some((id, String::new()));
        } else if line.contains("</user-code>") {
            if let Some((id, body)) = cur.take() {
                out.insert(id, body);
            }
        } else if let Some((_, body)) = cur.as_mut() {
            body.push_str(line);
        }
    }
    out
}

fn open_id(line: &str) -> Option<String> {
    let i = line.find("<user-code id=")?;
    let rest = &line[i + "<user-code id=".len()..];
    let end = rest.find('>')?;
    Some(rest[..end].trim_matches('"').to_string())
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Merge {
    pub text: String,
    /// Regions taken from the file on disk.
    pub kept: Vec<String>,
    /// Regions on disk that the new output no longer has: id → text.
    pub orphans: BTreeMap<String, String>,
}

/// Put the old file's region contents into the newly generated text.
/// `design_owned` regions (custom code from the design) keep the generated
/// content; if the old one differed it is reported as an orphan so nothing is lost.
pub fn merge(new: &str, old: &str, design_owned: &[String]) -> Merge {
    let old_regions = regions(old);
    let mut m = Merge::default();
    let mut seen = Vec::new();
    let mut skipping = false;
    let mut cur_id = String::new();
    let mut cur_new = String::new();
    for line in new.split_inclusive('\n') {
        if let Some(id) = open_id(line) {
            m.text.push_str(line);
            seen.push(id.clone());
            cur_id = id;
            cur_new.clear();
            skipping = true;
            continue;
        }
        if skipping && line.contains("</user-code>") {
            let owned = design_owned.contains(&cur_id);
            match old_regions.get(&cur_id) {
                Some(old_body) if !owned => {
                    m.text.push_str(old_body);
                    if *old_body != cur_new {
                        m.kept.push(cur_id.clone());
                    }
                }
                Some(old_body) => {
                    m.text.push_str(&cur_new);
                    if *old_body != cur_new && !old_body.trim().is_empty() {
                        m.orphans.insert(cur_id.clone(), old_body.clone());
                    }
                }
                None => m.text.push_str(&cur_new),
            }
            m.text.push_str(line);
            skipping = false;
            continue;
        }
        if skipping {
            cur_new.push_str(line);
        } else {
            m.text.push_str(line);
        }
    }
    if skipping {
        m.text.push_str(&cur_new); // unterminated in our own output: keep as generated
    }
    for (id, body) in old_regions {
        if !seen.contains(&id) && !body.trim().is_empty() {
            m.orphans.insert(id, body);
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_user_regions_and_reports_orphans() {

        let edited = "a\n// <user-code id=setup>\nled(1);\n// </user-code>\nb\n# <user-code id=gone>\nx = 1\n# </user-code>\n";
        let gen2 = "A\n// <user-code id=setup>\n// your code\n// </user-code>\nB\n";
        let m = merge(gen2, edited, &[]);
        assert_eq!(m.text, "A\n// <user-code id=setup>\nled(1);\n// </user-code>\nB\n");
        assert_eq!(m.kept, vec!["setup"]);
        assert_eq!(m.orphans.get("gone").map(String::as_str), Some("x = 1\n"));
        // Merging again is stable.
        assert_eq!(merge(gen2, &m.text, &[]).text, m.text);
        // Design-owned: generated wins, the old text is reported.
        let owned = merge(gen2, edited, &["setup".into()]);
        assert!(owned.text.contains("// your code"));
        assert_eq!(owned.orphans.get("setup").map(String::as_str), Some("led(1);\n"));
        assert_eq!(regions("<!-- <user-code id=\"x\"> -->\nhi\n<!-- </user-code> -->\n").get("x").map(String::as_str), Some("hi\n"));
    }
}
