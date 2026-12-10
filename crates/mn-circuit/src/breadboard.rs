//! Breadboards with real tie-point connectivity.
//!
//! Local coordinates are 0.1 in pitches. Terminal column `c` is at x = c;
//! rows (boards with rails): tp 1, tn 2 (top + and −), a–e 4–8, f–j 11–15
//! (e and f are 0.3 in apart, so DIPs straddle the channel), bp 17, bn 18.
//! Mini boards have no rails: a–e 1–5, f–j 8–12.
//!
//! Hole ids: "a12", and rail holes by the column they line up with: "tp3",
//! "tn3", "bp3", "bn3". Rails come in groups of five with a gap; full boards
//! split each rail in the middle (between columns 31 and 33) unless bridged.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BoardKind {
    /// 830 tie points, 63 columns.
    Full,
    /// 400 tie points, 30 columns.
    Half,
    /// 170 tie points, 17 columns, no rails.
    Mini,
}

impl BoardKind {
    pub fn cols(self) -> u32 {
        match self {
            BoardKind::Full => 63,
            BoardKind::Half => 30,
            BoardKind::Mini => 17,
        }
    }
    pub fn has_rails(self) -> bool {
        self != BoardKind::Mini
    }
    pub fn parse(s: &str) -> Option<BoardKind> {
        match s.to_ascii_lowercase().as_str() {
            "full" | "830" => Some(BoardKind::Full),
            "half" | "400" => Some(BoardKind::Half),
            "mini" | "170" => Some(BoardKind::Mini),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Hole {
    pub id: String,
    pub x: f64,
    pub y: f64,
}

pub const ROWS: [&str; 10] = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"];
pub const RAILS: [&str; 4] = ["tp", "tn", "bp", "bn"];

#[derive(Debug, Clone, Copy)]
pub struct Layout {
    pub kind: BoardKind,
    pub split: bool,
}

impl Layout {
    pub fn new(kind: BoardKind, split: bool) -> Layout {
        Layout {
            kind,
            split: split && kind == BoardKind::Full,
        }
    }
    /// Board outline size in pitches (x from 0, y from 0).
    pub fn size(&self) -> (f64, f64) {
        let w = self.kind.cols() as f64 + 1.0;
        if self.kind.has_rails() {
            (w, 19.0)
        } else {
            (w, 13.0)
        }
    }
    pub fn row_y(&self, row: &str) -> Option<f64> {
        let rails = self.kind.has_rails();
        if let Some(i) = ROWS.iter().position(|r| *r == row) {
            let base = if rails { 4.0 } else { 1.0 };
            return Some(base + i as f64 + if i >= 5 { 2.0 } else { 0.0 });
        }
        if !rails {
            return None;
        }
        match row {
            "tp" => Some(1.0),
            "tn" => Some(2.0),
            "bp" => Some(17.0),
            "bn" => Some(18.0),
            _ => None,
        }
    }
    /// Columns that have rail holes.
    pub fn rail_cols(&self) -> Vec<u32> {
        let (start, groups) = match self.kind {
            BoardKind::Full => (3, 10),
            BoardKind::Half => (2, 5),
            BoardKind::Mini => return vec![],
        };
        (0..groups)
            .flat_map(|g| (0..5).map(move |k| start + g * 6 + k))
            .collect()
    }
    pub fn holes(&self) -> Vec<Hole> {
        let mut v = Vec::new();
        let rc = self.rail_cols();
        for r in RAILS.iter().take(2) {
            for c in &rc {
                v.push(Hole {
                    id: format!("{r}{c}"),
                    x: *c as f64,
                    y: self.row_y(r).unwrap(),
                });
            }
        }
        for r in ROWS {
            for c in 1..=self.kind.cols() {
                v.push(Hole {
                    id: format!("{r}{c}"),
                    x: c as f64,
                    y: self.row_y(r).unwrap(),
                });
            }
        }
        for r in RAILS.iter().skip(2) {
            for c in &rc {
                v.push(Hole {
                    id: format!("{r}{c}"),
                    x: *c as f64,
                    y: self.row_y(r).unwrap(),
                });
            }
        }
        v
    }
    fn parse(&self, hole: &str) -> Option<(String, u32)> {
        let h = hole.trim().to_ascii_lowercase();
        let split = h.find(|c: char| c.is_ascii_digit())?;
        let (row, col) = h.split_at(split);
        let col: u32 = col.parse().ok()?;
        if ROWS.contains(&row) {
            if (1..=self.kind.cols()).contains(&col) {
                return Some((row.into(), col));
            }
            return None;
        }
        if RAILS.contains(&row) && self.kind.has_rails() && self.rail_cols().contains(&col) {
            return Some((row.into(), col));
        }
        None
    }
    pub fn is_hole(&self, hole: &str) -> bool {
        self.parse(hole).is_some()
    }
    /// Local position of a hole.
    pub fn hole_pos(&self, hole: &str) -> Option<(f64, f64)> {
        let (r, c) = self.parse(hole)?;
        Some((c as f64, self.row_y(&r)?))
    }
    /// The hole at a local position (within 0.01 pitch).
    pub fn hole_at(&self, x: f64, y: f64) -> Option<String> {
        let (cx, cy) = (x.round(), y.round());
        if (x - cx).abs() > 0.01 || (y - cy).abs() > 0.01 || cx < 1.0 {
            return None;
        }
        let c = cx as u32;
        let row = ROWS
            .iter()
            .chain(RAILS.iter())
            .find(|r| self.row_y(r) == Some(cy))?;
        let id = format!("{row}{c}");
        self.is_hole(&id).then_some(id)
    }
    /// Tie-point group: every hole in a group is the same node.
    pub fn group_of(&self, hole: &str) -> Option<String> {
        let (r, c) = self.parse(hole)?;
        if let Some(i) = ROWS.iter().position(|x| *x == r) {
            return Some(format!("c{c}{}", if i < 5 { "t" } else { "b" }));
        }
        if self.split {
            Some(format!("{r}{}", if c <= 31 { "L" } else { "R" }))
        } else {
            Some(r)
        }
    }
    /// Human name of a hole's strip: "column 12 (a–e)", "top + rail".
    pub fn describe(&self, hole: &str) -> String {
        match self.parse(hole) {
            Some((r, c)) if ROWS.contains(&r.as_str()) => format!(
                "column {c} ({})",
                if ROWS.iter().position(|x| *x == r).unwrap() < 5 {
                    "a–e"
                } else {
                    "f–j"
                }
            ),
            Some((r, _)) => format!(
                "{} {} rail",
                if r.starts_with('t') { "top" } else { "bottom" },
                if r.ends_with('p') { "+" } else { "−" }
            ),
            None => hole.to_string(),
        }
    }
    /// Hole ids in a group.
    pub fn group_holes(&self, group: &str) -> Vec<String> {
        self.holes()
            .into_iter()
            .filter(|h| self.group_of(&h.id).as_deref() == Some(group))
            .map(|h| h.id)
            .collect()
    }
}
