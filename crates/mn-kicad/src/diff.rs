//! Semantic diff: footprints/symbols/sheets are matched by reference
//! designator (UUID fallback, see `Doc::new`); tracks, wires, vias and other
//! geometry are matched by exact geometry.

use crate::model::*;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Unchanged,
    Added,
    Removed,
    Modified,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub status: Status,
    pub old: Option<usize>,
    pub new: Option<usize>,
    pub detail: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Counts {
    pub added: usize,
    pub removed: usize,
    pub changed: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Change {
    pub status: Status,
    pub kind: &'static str,
    pub key: String,
    pub detail: String,
    /// Where to centre the view (mm).
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub kind: DocKind,
    pub identical: bool,
    /// Per item kind (`footprint`, `track`, `wire`, …); only kinds that changed.
    pub stats: BTreeMap<&'static str, Counts>,
    pub changes: Vec<Change>,
    /// Geometry changes beyond the list cap are counted in `stats` only.
    pub truncated: bool,
}

const GEOMETRY_LIST_CAP: usize = 400;

fn describe(o: &Item, n: &Item) -> String {
    let mut parts: Vec<String> = Vec::new();
    let d = dist(o.at, n.at);
    if d > 0.001 {
        parts.push(format!("moved {d:.2} mm"));
    }
    if (o.rot - n.rot).rem_euclid(360.0).min((n.rot - o.rot).rem_euclid(360.0)) > 0.01 {
        parts.push(format!("rotated {}° → {}°", o.rot, n.rot));
    }
    if o.value != n.value {
        parts.push(format!("value {} → {}", o.value, n.value));
    }
    if o.layer != n.layer {
        parts.push(format!("layer {} → {}", o.layer, n.layer));
    }
    if o.lib != n.lib {
        parts.push(format!("{} → {}", o.lib, n.lib));
    }
    let changed_props: Vec<&str> = o.props.keys().chain(n.props.keys()).filter(|k| !matches!(k.as_str(), "Reference" | "Value") && o.props.get(*k) != n.props.get(*k)).map(String::as_str).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    if !changed_props.is_empty() && !changed_props.iter().all(|k| matches!(*k, "Sheetfile")) {
        parts.push(format!("properties changed ({})", changed_props.join(", ")));
    }
    parts.join(", ")
}

pub fn pair(old: &Doc, new: &Doc) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut old_keyed: HashMap<(Kind, &str), usize> = HashMap::new();
    let mut old_sigs: HashMap<String, Vec<usize>> = HashMap::new();
    let mut used = vec![false; old.items.len()];
    for (i, it) in old.items.iter().enumerate() {
        if it.kind.keyed() {
            old_keyed.insert((it.kind, it.key.as_str()), i);
        } else {
            old_sigs.entry(it.sig()).or_default().push(i);
        }
    }
    for (j, n) in new.items.iter().enumerate() {
        if n.kind.keyed() {
            match old_keyed.get(&(n.kind, n.key.as_str())) {
                Some(&i) => {
                    used[i] = true;
                    let o = &old.items[i];
                    let mut detail = describe(o, n);
                    if detail.is_empty() && o.shapes != n.shapes {
                        detail = "shape changed".into();
                    }
                    let status = if detail.is_empty() { Status::Unchanged } else { Status::Modified };
                    out.push(Entry { status, old: Some(i), new: Some(j), detail });
                }
                None => out.push(Entry { status: Status::Added, old: None, new: Some(j), detail: String::new() }),
            }
        } else {
            match old_sigs.get_mut(&n.sig()).and_then(Vec::pop) {
                Some(i) => {
                    used[i] = true;
                    out.push(Entry { status: Status::Unchanged, old: Some(i), new: Some(j), detail: String::new() });
                }
                None => out.push(Entry { status: Status::Added, old: None, new: Some(j), detail: String::new() }),
            }
        }
    }
    for (i, u) in used.iter().enumerate() {
        if !u {
            out.push(Entry { status: Status::Removed, old: Some(i), new: None, detail: String::new() });
        }
    }
    out
}

pub fn diff(old: &Doc, new: &Doc) -> Summary {
    let entries = pair(old, new);
    let mut stats: BTreeMap<&'static str, Counts> = BTreeMap::new();
    let mut keyed = Vec::new();
    let mut geom = Vec::new();
    for e in &entries {
        if e.status == Status::Unchanged {
            continue;
        }
        let item = e.new.map(|j| &new.items[j]).or_else(|| e.old.map(|i| &old.items[i])).expect("entry has an item");
        let c = stats.entry(item.kind.name()).or_default();
        match e.status {
            Status::Added => c.added += 1,
            Status::Removed => c.removed += 1,
            _ => c.changed += 1,
        }
        let (x, y) = item.centre();
        let detail = match e.status {
            Status::Modified => e.detail.clone(),
            _ => {
                let d = if item.value.is_empty() { item.lib.clone() } else { format!("{} {}", item.value, item.lib).trim().to_string() };
                if item.kind.keyed() { d } else { item.layer.clone() }
            }
        };
        let ch = Change { status: e.status, kind: item.kind.name(), key: item.key.clone(), detail, x, y };
        if item.kind.keyed() { keyed.push(ch) } else { geom.push(ch) }
    }
    let truncated = geom.len() > GEOMETRY_LIST_CAP;
    geom.truncate(GEOMETRY_LIST_CAP);
    keyed.sort_by(|a, b| (a.kind, &a.key).cmp(&(b.kind, &b.key)));
    keyed.extend(geom);
    Summary { kind: new.kind, identical: stats.is_empty(), stats, changes: keyed, truncated }
}
