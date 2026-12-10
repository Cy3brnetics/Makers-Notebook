//! Skill cards: measured pass rates per model and task family, written by the
//! eval harness to `<project>/.maker/ai/skills.json`. The parse type is
//! `mn_eval::skills::SkillCards` (the harness owns the file format); this
//! module adds the routing view: a lookup by model ref, an "unmeasured is
//! `None`" pass rate, and the [`Tier`] rank used for escalation.
//!
//! A missing or unreadable file is not an error: routing then uses the default
//! rule table by tier ([`crate::route::Rules::default`]).

pub use mn_eval::skills::{Score as PassTotal, SkillCard as ModelCard, SkillCards};
pub use mn_eval::task::Family;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::Path;

/// Model size class. Order is capability order (2b lowest). The two cloud
/// tiers share one rank: neither counts as an escalation of the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Tier {
    #[serde(rename = "2b")]
    T2b,
    #[serde(rename = "4b")]
    T4b,
    #[serde(rename = "6b")]
    T6b,
    #[serde(rename = "9b")]
    T9b,
    #[serde(rename = "cloud-fast")]
    CloudFast,
    #[serde(rename = "cloud-small")]
    CloudSmall,
}

impl Tier {
    pub const ALL: [Tier; 6] = [Tier::T2b, Tier::T4b, Tier::T6b, Tier::T9b, Tier::CloudFast, Tier::CloudSmall];

    /// Capability rank: 0 (2b) … 4 (cloud).
    pub fn rank(self) -> u8 {
        match self {
            Tier::T2b => 0,
            Tier::T4b => 1,
            Tier::T6b => 2,
            Tier::T9b => 3,
            Tier::CloudFast | Tier::CloudSmall => 4,
        }
    }

    pub const MAX_RANK: u8 = 4;

    pub fn as_str(self) -> &'static str {
        match self {
            Tier::T2b => "2b",
            Tier::T4b => "4b",
            Tier::T6b => "6b",
            Tier::T9b => "9b",
            Tier::CloudFast => "cloud-fast",
            Tier::CloudSmall => "cloud-small",
        }
    }

    pub fn parse(s: &str) -> Option<Tier> {
        Tier::ALL.into_iter().find(|t| t.as_str().eq_ignore_ascii_case(s.trim()))
    }

    /// A small local tier (the ones that escalate after repeated failures).
    pub fn is_cloud(self) -> bool {
        self.rank() == Self::MAX_RANK
    }

    /// The tier a model name suggests, from its parameter count (`qwen3-4b`,
    /// `gemma-4-E4B`, `Qwen3.5-9B`). Unknown local models count as 4b.
    pub fn guess_local(name: &str) -> Tier {
        let n = name.to_ascii_lowercase();
        let mut best: Option<f32> = None;
        let bytes: Vec<char> = n.chars().collect();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i].is_ascii_digit() {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == '.') {
                    i += 1;
                }
                if i < bytes.len() && bytes[i] == 'b' && (i + 1 == bytes.len() || !bytes[i + 1].is_ascii_alphabetic()) {
                    let prev_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == 'e';
                    if let (true, Ok(v)) = (prev_ok, bytes[start..i].iter().collect::<String>().parse::<f32>()) {
                        best = Some(v);
                    }
                }
            } else {
                i += 1;
            }
        }
        match best {
            Some(v) if v <= 3.0 => Tier::T2b,
            Some(v) if v <= 5.0 => Tier::T4b,
            Some(v) if v <= 7.5 => Tier::T6b,
            Some(_) => Tier::T9b,
            None => Tier::T4b,
        }
    }
}

impl fmt::Display for Tier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The project's cards; `None` when the file is missing, unreadable or of a
/// newer version (routing then uses the default rule table).
pub fn load(project_root: &Path) -> Option<SkillCards> {
    SkillCards::parse(&std::fs::read_to_string(mn_eval::skills::path_for(project_root)).ok()?).ok()
}

/// The card for a model ref. Exact match first, then the part after the
/// provider (`engine/qwen3-4b` matches a card for `qwen3-4b`) or before
/// a `model:` prefix.
pub fn card<'a>(cards: &'a SkillCards, model_ref: &str) -> Option<&'a ModelCard> {
    let r = model_ref.trim().trim_start_matches("model:");
    cards.models.get(model_ref).or_else(|| cards.models.get(r)).or_else(|| {
        let tail = r.rsplit('/').next().unwrap_or(r);
        cards.models.iter().find(|(k, _)| k.rsplit('/').next().unwrap_or(k).eq_ignore_ascii_case(tail)).map(|(_, v)| v)
    })
}

/// Pass rate for a family; `None` when nothing was measured.
pub fn rate(card: &ModelCard, f: Family) -> Option<f64> {
    let s = card.families.get(f.as_str())?;
    (s.total > 0).then(|| s.pass.min(s.total) as f64 / s.total as f64)
}

/// The card's tier, when it names one this crate knows.
pub fn tier(card: &ModelCard) -> Option<Tier> {
    Tier::parse(&card.tier)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_eval_harness_file() {
        let text = r#"{"version":1,"updated":"2026-11-20T08:00:00Z","models":{
            "engine/qwen3-4b":{"tier":"4b","families":{"manager":{"pass":8,"total":10},"code":{"pass":3,"total":10}},"avg_tokens":900,"avg_ms":2100,"cost_usd":0},
            "claude-code:haiku":{"tier":"cloud-small","families":{"code":{"pass":9,"total":10}},"avg_tokens":3000,"avg_ms":9000,"cost_usd":0.02}}}"#;
        let c = SkillCards::parse(text).unwrap();
        let q = card(&c, "engine/qwen3-4b").unwrap();
        assert_eq!(tier(q), Some(Tier::T4b));
        assert_eq!(rate(q, Family::Manager), Some(0.8));
        assert_eq!(rate(q, Family::Voice), None, "unmeasured is None, not 0");
        assert!(card(&c, "lmstudio/qwen3-4b").is_some(), "matched by model name");
        assert!(card(&c, "model:engine/qwen3-4b").is_some());
        assert_eq!(tier(card(&c, "claude-code:haiku").unwrap()), Some(Tier::CloudSmall));
        // What the harness writes, the manager reads.
        let mut out = SkillCards::default();
        out.put("engine/qwen3-4b", q.clone(), "now");
        assert_eq!(card(&SkillCards::parse(&out.to_json()).unwrap(), "qwen3-4b"), Some(q));
    }

    #[test]
    fn newer_or_broken_files_fall_back() {
        assert!(SkillCards::parse(r#"{"version":2,"updated":"","models":{}}"#).is_err());
        assert!(SkillCards::parse("not json").is_err());
        let d = std::env::temp_dir().join(format!("mn-manager-skills-{}", std::process::id()));
        assert!(load(&d).is_none());
    }

    #[test]
    fn tiers_from_names() {
        for (name, t) in [("engine/Qwen3.5-2B-Q4_K_M", Tier::T2b), ("lmstudio/qwen3-4b", Tier::T4b), ("gemma-4-E4B-it-Q4", Tier::T4b), ("mistral-7b", Tier::T6b), ("Qwen3.5-9B", Tier::T9b), ("mystery", Tier::T4b)] {
            assert_eq!(Tier::guess_local(name), t, "{name}");
        }
        assert_eq!(Tier::CloudFast.rank(), Tier::CloudSmall.rank());
        assert!(Tier::T9b.rank() < Tier::CloudFast.rank());
        assert_eq!(Tier::parse("cloud-fast"), Some(Tier::CloudFast));
    }
}
