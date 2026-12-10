//! Answer normalisation and voting, done by code.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::util::{norm_text, prefix_scale};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoteMode {
    /// Normalised text equality.
    Exact,
    /// The first number (SI prefix applied), 4 significant digits.
    Numeric,
    /// The chosen option.
    Choice,
    /// Equality of one JSON field.
    JsonField(String),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Tally {
    /// Index of the first candidate with the winning key.
    pub winner: usize,
    pub key: String,
    /// (key, votes), most votes first, ties in first-seen order.
    pub counts: Vec<(String, usize)>,
    /// Winner's share of the votes that could be read.
    pub agreement: f32,
}

/// The first number in `text`, with a following SI-prefixed unit applied
/// ("15 mA" → 0.015).
pub fn first_number(text: &str) -> Option<f64> {
    let re = regex::Regex::new(r"(-?\d+(?:\.\d+)?(?:[eE]-?\d+)?)\s*([kKMmunpµ]?(?:A|V|W|F|H|Hz|ohm|Ω|s|g|m)?)\b").expect("static regex");
    let c = re.captures(text)?;
    let v: f64 = c[1].parse().ok()?;
    let unit = c.get(2).map_or("", |m| m.as_str());
    Some(v * prefix_scale(unit))
}

fn sig4(x: f64) -> String {
    if x == 0.0 {
        return "0".into();
    }
    format!("{:.3e}", x)
}

/// The comparison key of a candidate under `mode`.
pub fn key(v: &Value, mode: &VoteMode) -> Option<String> {
    match mode {
        VoteMode::Exact | VoteMode::Choice => v.as_str().map(norm_text).or_else(|| Some(mn_tune::canonical_json(v))),
        VoteMode::Numeric => first_number(v.as_str().unwrap_or(&v.to_string())).map(sig4),
        VoteMode::JsonField(f) => v.get(f).map(|x| x.as_str().map(norm_text).unwrap_or_else(|| mn_tune::canonical_json(x))),
    }
}

/// Majority vote; ties go to the earliest candidate.
pub fn vote(cands: &[Value], mode: &VoteMode) -> Option<Tally> {
    let mut order: Vec<String> = Vec::new();
    let mut counts: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for (i, c) in cands.iter().enumerate() {
        let Some(k) = key(c, mode) else { continue };
        let e = counts.entry(k.clone()).or_insert((0, i));
        if e.0 == 0 {
            order.push(k);
        }
        e.0 += 1;
    }
    let total: usize = counts.values().map(|v| v.0).sum();
    if total == 0 {
        return None;
    }
    let mut list: Vec<(String, usize, usize)> = order.iter().map(|k| (k.clone(), counts[k].0, counts[k].1)).collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then(a.2.cmp(&b.2)));
    let (k, n, first) = list[0].clone();
    Some(Tally { winner: first, key: k, counts: list.into_iter().map(|(k, n, _)| (k, n)).collect(), agreement: n as f32 / total as f32 })
}

/// For code: the first candidate that passes the check.
pub fn first_passing<T>(cands: &[T], pass: impl FnMut(&T) -> bool) -> Option<usize> {
    cands.iter().position(pass)
}

#[cfg(test)]
mod t {
    use super::*;
    use serde_json::json;

    #[test]
    fn numeric_vote_normalises_units() {
        let c = [json!("I = 15 mA"), json!("The current is 0.015 A"), json!("0.15 A")];
        let t = vote(&c, &VoteMode::Numeric).unwrap();
        assert_eq!(t.winner, 0);
        assert_eq!(t.counts[0].1, 2);
        assert!((t.agreement - 2.0 / 3.0).abs() < 1e-6);
    }

    #[test]
    fn exact_vote_ignores_case_and_punctuation() {
        let c = [json!("Blue."), json!("red"), json!("blue"), json!("RED"), json!(" blue ")];
        let t = vote(&c, &VoteMode::Exact).unwrap();
        assert_eq!(t.key, "blue");
        assert_eq!(t.winner, 0);
    }

    #[test]
    fn tie_goes_to_first_and_json_field() {
        let c = [json!({"v": "b", "x": 1}), json!({"v": "a"}), json!({"v": "a"}), json!({"v": "b"})];
        let t = vote(&c, &VoteMode::JsonField("v".into())).unwrap();
        assert_eq!(t.key, "b");
        assert_eq!(t.winner, 0);
        assert_eq!(first_passing(&[1, 4, 6], |x| x % 2 == 0), Some(1));
    }
}
