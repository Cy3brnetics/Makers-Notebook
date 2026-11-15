//! Mindmap outline: headings and list items as one tree.
//!
//! Ranks decide nesting: a heading of level n has rank n, a list item has
//! rank 10 + indent. A node's parent is the nearest earlier node with a
//! lower rank. The first H1 (if it comes before any other heading) is the
//! root; otherwise a virtual root holds everything.

use crate::{fence_mask, heading, indent_of, list_item, Doc, EditError};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NodeKind {
    Root,
    Heading { level: usize },
    Item { indent: usize },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Node {
    /// 0-based line, `None` for a virtual root.
    pub line: Option<usize>,
    pub text: String,
    pub kind: NodeKind,
    pub checked: Option<bool>,
    pub children: Vec<Node>,
}

#[derive(Debug, Clone)]
struct Flat {
    line: usize,
    rank: usize,
    kind: NodeKind,
    text: String,
    checked: Option<bool>,
}

fn flatten(doc: &Doc) -> Vec<Flat> {
    let mask = fence_mask(&doc.lines);
    let mut out = Vec::new();
    for (i, l) in doc.lines.iter().enumerate() {
        if mask[i] {
            continue;
        }
        if let Some((level, t)) = heading(l) {
            out.push(Flat { line: i, rank: level, kind: NodeKind::Heading { level }, text: t.to_owned(), checked: None });
        } else if let Some(item) = list_item(l) {
            out.push(Flat {
                line: i,
                rank: 10 + item.indent,
                kind: NodeKind::Item { indent: item.indent },
                text: item.text.to_owned(),
                checked: item.checked,
            });
        }
    }
    out
}

pub fn parse(text: &str) -> Node {
    parse_doc(&Doc::parse(text))
}

fn parse_doc(doc: &Doc) -> Node {
    let mut flat = flatten(doc);
    let root_h1 = matches!(flat.first(), Some(f) if f.rank == 1) && flat.iter().skip(1).all(|f| f.rank != 1);
    let mut root = if root_h1 {
        let f = flat.remove(0);
        Node { line: Some(f.line), text: f.text, kind: NodeKind::Root, checked: None, children: Vec::new() }
    } else {
        Node { line: None, text: String::new(), kind: NodeKind::Root, checked: None, children: Vec::new() }
    };
    // Build with an explicit stack of (rank, path-into-tree).
    let mut stack: Vec<(usize, Vec<usize>)> = vec![(0, Vec::new())];
    for f in flat {
        while stack.last().is_some_and(|(r, _)| *r >= f.rank) {
            stack.pop();
        }
        let path = stack.last().map(|(_, p)| p.clone()).unwrap_or_default();
        let mut parent = &mut root;
        for &k in &path {
            parent = &mut parent.children[k];
        }
        parent.children.push(Node { line: Some(f.line), text: f.text, kind: f.kind, checked: f.checked, children: Vec::new() });
        let mut child_path = path;
        child_path.push(parent.children.len() - 1);
        stack.push((f.rank, child_path));
    }
    root
}

fn find(node: &Node, line: usize) -> Option<&Node> {
    if node.line == Some(line) {
        return Some(node);
    }
    node.children.iter().find_map(|c| find(c, line))
}

/// Exclusive end line of a node's block.
fn block_end(doc: &Doc, node: &Node) -> usize {
    let start = node.line.unwrap_or(0);
    let n = doc.lines.len();
    match node.kind {
        NodeKind::Root => n,
        NodeKind::Heading { level } => {
            let mask = fence_mask(&doc.lines);
            (start + 1..n)
                .find(|&i| !mask[i] && heading(&doc.lines[i]).is_some_and(|(l, _)| l <= level))
                .unwrap_or(n)
        }
        NodeKind::Item { indent } => {
            let mut end = start + 1;
            let mut i = start + 1;
            while i < n {
                let l = &doc.lines[i];
                if l.trim().is_empty() {
                    i += 1;
                    continue;
                }
                if indent_of(l) > indent && heading(l).is_none() {
                    end = i + 1;
                    i += 1;
                } else {
                    break;
                }
            }
            end
        }
    }
}

fn level_of(node: &Node, doc: &Doc) -> usize {
    match node.kind {
        NodeKind::Heading { level } => level,
        NodeKind::Root => node.line.and_then(|l| heading(&doc.lines[l])).map(|(lv, _)| lv).unwrap_or(0),
        NodeKind::Item { .. } => 0,
    }
}

fn reindent(line: &str, delta: isize) -> String {
    if line.trim().is_empty() {
        return line.to_owned();
    }
    let cur = indent_of(line) as isize;
    let new = (cur + delta).max(0) as usize;
    format!("{}{}", " ".repeat(new), line.trim_start())
}

fn relevel(line: &str, delta: isize) -> String {
    match heading(line) {
        Some((lv, t)) => {
            let n = (lv as isize + delta).clamp(1, 6) as usize;
            format!("{} {}", "#".repeat(n), t)
        }
        None => line.to_owned(),
    }
}

pub fn rename(text: &str, line: usize, new_text: &str) -> Result<String, EditError> {
    if new_text.contains('\n') {
        return Err(EditError::Invalid("node text must be one line".into()));
    }
    let mut doc = Doc::parse(text);
    let l = doc.lines.get(line).ok_or(EditError::NoNode(line))?.clone();
    doc.lines[line] = if let Some((lv, _)) = heading(&l) {
        format!("{} {}", "#".repeat(lv), new_text.trim())
    } else if let Some(item) = list_item(&l) {
        let prefix = &l[..l.len() - item.text.len()];
        format!("{prefix}{}", new_text.trim())
    } else {
        return Err(EditError::NoNode(line));
    };
    Ok(doc.render())
}

/// Insert position for a new item child of `parent`: after its last item
/// child, before any child heading.
fn item_insert_line(doc: &Doc, parent: &Node) -> usize {
    let last_item = parent.children.iter().rfind(|c| matches!(c.kind, NodeKind::Item { .. }));
    match (last_item, parent.kind) {
        (Some(c), _) => block_end(doc, c),
        (None, NodeKind::Item { .. }) => parent.line.unwrap() + 1,
        (None, _) => {
            let first_heading = parent.children.iter().find(|c| matches!(c.kind, NodeKind::Heading { .. }));
            match (first_heading, parent.line) {
                (Some(h), _) => {
                    let mut at = h.line.unwrap();
                    while at > 0 && doc.lines[at - 1].trim().is_empty() && Some(at - 1) != parent.line {
                        at -= 1;
                    }
                    at
                }
                (None, Some(l)) => {
                    let end = block_end(doc, parent);
                    let mut at = end;
                    while at > l + 1 && doc.lines[at - 1].trim().is_empty() {
                        at -= 1;
                    }
                    at
                }
                (None, None) => doc.lines.len(),
            }
        }
    }
}

fn parent_item_indent(parent: &Node) -> usize {
    match parent.kind {
        NodeKind::Item { indent } => indent + 2,
        _ => 0,
    }
}

/// Add a list item under `parent` (`None` = root).
pub fn add_child(text: &str, parent: Option<usize>, new_text: &str) -> Result<String, EditError> {
    if new_text.contains('\n') {
        return Err(EditError::Invalid("node text must be one line".into()));
    }
    let mut doc = Doc::parse(text);
    let root = parse_doc(&doc);
    let p = match parent {
        Some(l) => find(&root, l).ok_or(EditError::NoNode(l))?,
        None => &root,
    };
    let at = item_insert_line(&doc, p);
    doc.lines.insert(at, format!("{}- {}", " ".repeat(parent_item_indent(p)), new_text.trim()));
    Ok(doc.render())
}

pub fn delete(text: &str, line: usize) -> Result<String, EditError> {
    let mut doc = Doc::parse(text);
    let root = parse_doc(&doc);
    let node = find(&root, line).ok_or(EditError::NoNode(line))?;
    if node.kind == NodeKind::Root {
        return Err(EditError::Invalid("cannot delete the root".into()));
    }
    let end = block_end(&doc, node);
    doc.lines.drain(line..end);
    Ok(doc.render())
}

/// Move the node on `line` (with its subtree) under `new_parent` at `index`
/// among siblings of the same kind (items or headings).
pub fn move_node(text: &str, line: usize, new_parent: Option<usize>, index: usize) -> Result<String, EditError> {
    let mut doc = Doc::parse(text);
    let root = parse_doc(&doc);
    let node = find(&root, line).ok_or(EditError::NoNode(line))?.clone();
    if node.kind == NodeKind::Root {
        return Err(EditError::Invalid("cannot move the root".into()));
    }
    let end = block_end(&doc, &node);
    if let Some(p) = new_parent {
        find(&root, p).ok_or(EditError::NoNode(p))?;
        if (line..end).contains(&p) {
            return Err(EditError::Cycle);
        }
    }
    let target_line = new_parent;
    let mut block: Vec<String> = doc.lines.drain(line..end).collect();
    while block.len() > 1 && block.last().is_some_and(|l| l.trim().is_empty()) {
        block.pop();
    }
    let removed = end - line;
    let shift = |l: usize| if l >= end { l - removed } else { l };

    let root = parse_doc(&doc);
    let parent = match target_line {
        Some(l) => find(&root, shift(l)).ok_or(EditError::NoNode(l))?,
        None => &root,
    };
    let is_item = matches!(node.kind, NodeKind::Item { .. });
    if !is_item && matches!(parent.kind, NodeKind::Item { .. }) {
        return Err(EditError::Invalid("a heading cannot go inside a list item".into()));
    }

    // Transform the block for its new depth.
    match node.kind {
        NodeKind::Item { indent } => {
            let delta = parent_item_indent(parent) as isize - indent as isize;
            block = block.iter().map(|l| reindent(l, delta)).collect();
        }
        NodeKind::Heading { level } => {
            let delta = (level_of(parent, &doc) + 1) as isize - level as isize;
            let mask = fence_mask(&block);
            block = block.iter().zip(mask).map(|(l, m)| if m { l.clone() } else { relevel(l, delta) }).collect();
        }
        NodeKind::Root => unreachable!(),
    }

    let siblings: Vec<&Node> = parent
        .children
        .iter()
        .filter(|c| matches!(c.kind, NodeKind::Item { .. }) == is_item)
        .collect();
    let at = match siblings.get(index) {
        Some(s) => s.line.unwrap(),
        None if is_item => item_insert_line(&doc, parent),
        None => block_end(&doc, parent),
    };
    if !is_item {
        if at > 0 && doc.lines.get(at - 1).is_some_and(|l| !l.trim().is_empty()) {
            block.insert(0, String::new());
        }
        if doc.lines.get(at).is_some_and(|l| !l.trim().is_empty()) {
            block.push(String::new());
        }
    }
    for (k, l) in block.into_iter().enumerate() {
        doc.lines.insert(at + k, l);
    }
    Ok(doc.render())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAP: &str = "# Rover\n\n## Power\n- Battery\n  - 3S LiPo\n- BEC\n\n## Drive\n- Motors\n- [ ] ESC\n\n### Wheels\n- 120 mm\n";

    fn titles(n: &Node) -> Vec<String> {
        n.children.iter().map(|c| c.text.clone()).collect()
    }

    #[test]
    fn builds_tree() {
        let r = parse(MAP);
        assert_eq!(r.text, "Rover");
        assert_eq!(titles(&r), ["Power", "Drive"]);
        assert_eq!(titles(&r.children[0]), ["Battery", "BEC"]);
        assert_eq!(titles(&r.children[0].children[0]), ["3S LiPo"]);
        assert_eq!(titles(&r.children[1]), ["Motors", "ESC", "Wheels"]);
        assert_eq!(r.children[1].children[1].checked, Some(false));
        let virt = parse("- a\n- b\n");
        assert_eq!(virt.line, None);
        assert_eq!(titles(&virt), ["a", "b"]);
    }

    #[test]
    fn rename_and_add() {
        let t = rename(MAP, 3, "Battery pack").unwrap();
        assert!(t.contains("- Battery pack\n  - 3S LiPo"));
        let t = add_child(&t, Some(3), "XT60").unwrap();
        assert!(t.contains("  - 3S LiPo\n  - XT60\n- BEC"));
        let t = add_child(&t, Some(8), "Encoders").unwrap(); // Drive moved to line 8
        let r = parse(&t);
        assert_eq!(titles(&r.children[1]), ["Motors", "ESC", "Encoders", "Wheels"]);
        assert!(t.contains("- [ ] ESC\n- Encoders\n\n### Wheels"));
    }

    #[test]
    fn moves_item_with_subtree_and_reindents() {
        // Battery (line 3) under Motors (line 8).
        let t = move_node(MAP, 3, Some(8), 0).unwrap();
        let r = parse(&t);
        assert_eq!(titles(&r.children[0]), ["BEC"]);
        let motors = &r.children[1].children[0];
        assert_eq!(titles(motors), ["Battery"]);
        assert_eq!(titles(&motors.children[0]), ["3S LiPo"]);
        assert!(t.contains("- Motors\n  - Battery\n    - 3S LiPo\n"));
    }

    #[test]
    fn moves_item_to_heading_and_heading_to_root() {
        let t = move_node(MAP, 4, Some(2), 2).unwrap(); // 3S LiPo → Power, last
        assert_eq!(titles(&parse(&t).children[0]), ["Battery", "BEC", "3S LiPo"]);
        let t = move_node(MAP, 11, None, 0).unwrap(); // Wheels → root, first
        let r = parse(&t);
        assert_eq!(titles(&r), ["Wheels", "Power", "Drive"]);
        assert!(t.contains("## Wheels\n- 120 mm\n"));
    }

    #[test]
    fn rejects_cycles_and_headings_in_items() {
        assert_eq!(move_node(MAP, 2, Some(4), 0), Err(EditError::Cycle));
        assert!(matches!(move_node(MAP, 11, Some(8), 0), Err(EditError::Invalid(_))));
    }

    #[test]
    fn delete_removes_subtree() {
        let t = delete(MAP, 7).unwrap();
        assert_eq!(titles(&parse(&t)), ["Power"]);
        assert!(!t.contains("Wheels"));
    }
}
