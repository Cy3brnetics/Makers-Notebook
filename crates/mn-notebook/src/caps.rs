//! Capabilities (roadmap §3.18.3a) and per-device approvals.
//!
//! A note declares what its cells may do. The user approves that exact set
//! once per device; any change to the set asks again. Approvals live in
//! `.maker/notebook-approvals.json`, which is device-local (never synced).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Every capability a cell can be granted, with what it means for the user.
pub const KNOWN: &[(&str, &str)] = &[
    ("fs.read", "read files in this project"),
    ("fs.write", "create and change files in this project"),
    ("net", "use the network"),
    ("shell", "run shell commands (bash) in the sandbox"),
    ("serial.write", "send data to serial devices"),
    ("power.set", "change power-supply outputs"),
    ("printer.rerun", "re-run a verified calibration print"),
    ("ai", "send text to your configured AI model"),
    ("inventory.read", "read the parts inventory"),
    ("inventory.write", "change stock levels"),
];

/// Capabilities no cell may hold in this version: hardware outputs are never
/// driven from automation unattended (the project's safety rule).
pub const REFUSED: &[&str] = &["power.set", "serial.write", "printer.rerun"];

/// What a cell language needs before it can run at all.
pub fn required_for(lang: &str) -> &'static [&'static str] {
    match lang {
        "bash" | "sh" | "shell" => &["shell"],
        "http" => &["net"],
        _ => &[],
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Check {
    Ok,
    /// The declared set isn't approved on this device yet (or changed).
    NeedsApproval { caps: Vec<String> },
    /// The cell needs a capability the note doesn't declare.
    Missing { cap: String },
    Unknown { cap: String },
    Refused { cap: String },
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Store {
    /// note path -> the approved capability set.
    approved: BTreeMap<String, Vec<String>>,
}

pub const STORE_REL: &str = ".maker/notebook-approvals.json";

fn load(root: &Path) -> Store {
    std::fs::read(root.join(STORE_REL)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn approved(root: &Path, note: &str) -> Option<Vec<String>> {
    load(root).approved.get(note).cloned()
}

pub fn approve(root: &Path, note: &str, caps: &[String]) -> std::io::Result<()> {
    let mut s = load(root);
    let mut c = caps.to_vec();
    c.sort();
    c.dedup();
    s.approved.insert(note.to_string(), c);
    let p = root.join(STORE_REL);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(p, serde_json::to_vec_pretty(&s).expect("serializes"))
}

pub fn revoke(root: &Path, note: &str) -> std::io::Result<()> {
    let mut s = load(root);
    if s.approved.remove(note).is_some() {
        std::fs::write(root.join(STORE_REL), serde_json::to_vec_pretty(&s).expect("serializes"))?;
    }
    Ok(())
}

/// May a `lang` cell run in a note that declares `declared`?
pub fn check(root: &Path, note: &str, declared: &[String], lang: &str) -> Check {
    for c in declared {
        if !KNOWN.iter().any(|(k, _)| k == c) {
            return Check::Unknown { cap: c.clone() };
        }
        if REFUSED.contains(&c.as_str()) {
            return Check::Refused { cap: c.clone() };
        }
    }
    for need in required_for(lang) {
        if !declared.iter().any(|c| c == need) {
            return Check::Missing { cap: need.to_string() };
        }
    }
    // A note with no capabilities needs no approval: its cells get none.
    if declared.is_empty() {
        return Check::Ok;
    }
    match approved(root, note) {
        Some(a) if a == declared => Check::Ok,
        _ => Check::NeedsApproval { caps: declared.to_vec() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_flow_and_changes_ask_again() {
        let d = tempfile::tempdir().unwrap();
        let caps = vec!["fs.read".to_string(), "net".to_string()];
        assert_eq!(check(d.path(), "n.md", &caps, "python"), Check::NeedsApproval { caps: caps.clone() });
        approve(d.path(), "n.md", &caps).unwrap();
        assert_eq!(check(d.path(), "n.md", &caps, "python"), Check::Ok);
        // Adding a capability needs approval again; so does another note.
        let more = vec!["fs.read".to_string(), "fs.write".to_string(), "net".to_string()];
        assert!(matches!(check(d.path(), "n.md", &more, "python"), Check::NeedsApproval { .. }));
        assert!(matches!(check(d.path(), "other.md", &caps, "python"), Check::NeedsApproval { .. }));
        revoke(d.path(), "n.md").unwrap();
        assert!(matches!(check(d.path(), "n.md", &caps, "python"), Check::NeedsApproval { .. }));
    }

    #[test]
    fn languages_need_their_capability_and_hardware_is_refused() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(check(d.path(), "n.md", &[], "bash"), Check::Missing { cap: "shell".into() });
        assert_eq!(check(d.path(), "n.md", &[], "http"), Check::Missing { cap: "net".into() });
        assert_eq!(check(d.path(), "n.md", &[], "js"), Check::Ok);
        assert_eq!(check(d.path(), "n.md", &["power.set".into()], "js"), Check::Refused { cap: "power.set".into() });
        assert_eq!(check(d.path(), "n.md", &["root".into()], "js"), Check::Unknown { cap: "root".into() });
    }
}
