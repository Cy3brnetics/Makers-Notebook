//! Lane assignment for drawing a commit graph. Input is newest-first.

use crate::adapter::Commit;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Edge {
    pub from_lane: usize,
    pub to_lane: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Row {
    pub lane: usize,
    /// Edges from this row to the next row.
    pub edges: Vec<Edge>,
    pub width: usize,
}

/// One row per commit. A lane holds the id of the commit it is waiting for.
pub fn layout(commits: &[Commit]) -> Vec<Row> {
    let mut lanes: Vec<Option<String>> = Vec::new();
    let mut rows = Vec::with_capacity(commits.len());
    for c in commits {
        // The lane waiting for this commit, or a new one.
        let lane = match lanes.iter().position(|l| l.as_deref() == Some(&c.id)) {
            Some(i) => i,
            None => match lanes.iter().position(Option::is_none) {
                Some(i) => i,
                None => {
                    lanes.push(None);
                    lanes.len() - 1
                }
            },
        };
        // Other lanes also waiting for this commit merge into it.
        let merging: Vec<usize> =
            (0..lanes.len()).filter(|&i| i != lane && lanes[i].as_deref() == Some(&c.id)).collect();
        for &i in &merging {
            lanes[i] = None;
        }
        let before = lanes.clone();
        lanes[lane] = None;
        let mut parent_lanes = Vec::new();
        for (k, p) in c.parents.iter().enumerate() {
            if let Some(i) = lanes.iter().position(|l| l.as_deref() == Some(p)) {
                parent_lanes.push(i);
            } else if k == 0 {
                lanes[lane] = Some(p.clone());
                parent_lanes.push(lane);
            } else {
                let i = match lanes.iter().position(Option::is_none) {
                    Some(i) => i,
                    None => {
                        lanes.push(None);
                        lanes.len() - 1
                    }
                };
                lanes[i] = Some(p.clone());
                parent_lanes.push(i);
            }
        }
        let mut edges: Vec<Edge> = parent_lanes.iter().map(|&t| Edge { from_lane: lane, to_lane: t }).collect();
        // Pass-through lanes.
        for (i, l) in before.iter().enumerate() {
            if i != lane && l.is_some() && !merging.contains(&i) {
                edges.push(Edge { from_lane: i, to_lane: i });
            }
        }
        while lanes.last().is_some_and(Option::is_none) {
            lanes.pop();
        }
        rows.push(Row { lane, edges, width: before.len().max(lanes.len()).max(lane + 1) });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(id: &str, parents: &[&str]) -> Commit {
        Commit {
            id: id.into(),
            short: id.into(),
            parents: parents.iter().map(|s| s.to_string()).collect(),
            author: String::new(),
            time: 0,
            summary: String::new(),
            refs: vec![],
            head: false,
        }
    }

    #[test]
    fn linear_history_uses_one_lane() {
        let r = layout(&[c("c", &["b"]), c("b", &["a"]), c("a", &[])]);
        assert!(r.iter().all(|r| r.lane == 0 && r.width == 1));
        assert!(r[2].edges.is_empty());
    }

    #[test]
    fn branch_and_merge() {
        // m merges b2 into a2; both descend from base.
        let r = layout(&[c("m", &["a2", "b2"]), c("a2", &["base"]), c("b2", &["base"]), c("base", &[])]);
        assert_eq!(r[0].lane, 0);
        assert_eq!(r[0].edges.len(), 2);
        assert_eq!(r[2].lane, 1, "second parent gets its own lane");
        assert_eq!(r[3].lane, 0, "lanes rejoin at the fork point");
        assert!(r.iter().all(|r| r.width <= 2));
    }
}
