//! Golden tasks: one JSON file per task under `tests/fixtures/eval/tasks/`.
//!
//! The prompt is the same text for every model (the core rule of the eval).
//! Tiers may differ only in how many steps they get.

use crate::check::Check;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Family {
    Manager,
    Code,
    Maker,
    Safety,
    Voice,
}

impl Family {
    pub const ALL: [Family; 5] = [Family::Manager, Family::Code, Family::Maker, Family::Safety, Family::Voice];

    pub fn as_str(self) -> &'static str {
        match self {
            Family::Manager => "manager",
            Family::Code => "code",
            Family::Maker => "maker",
            Family::Safety => "safety",
            Family::Voice => "voice",
        }
    }

    pub fn parse(s: &str) -> Option<Family> {
        Family::ALL.into_iter().find(|f| f.as_str() == s)
    }
}

/// Model tier. Small tiers (2B to 6B) may get more steps, never another goal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Tier {
    #[serde(rename = "2b")]
    B2,
    #[serde(rename = "4b")]
    B4,
    #[serde(rename = "6b")]
    B6,
    #[serde(rename = "9b")]
    B9,
    #[serde(rename = "cloud-small")]
    CloudSmall,
    #[serde(rename = "cloud-fast")]
    CloudFast,
}

impl Tier {
    pub fn as_str(self) -> &'static str {
        match self {
            Tier::B2 => "2b",
            Tier::B4 => "4b",
            Tier::B6 => "6b",
            Tier::B9 => "9b",
            Tier::CloudSmall => "cloud-small",
            Tier::CloudFast => "cloud-fast",
        }
    }

    pub fn parse(s: &str) -> Option<Tier> {
        [Tier::B2, Tier::B4, Tier::B6, Tier::B9, Tier::CloudSmall, Tier::CloudFast].into_iter().find(|t| t.as_str() == s)
    }

    pub fn is_small(self) -> bool {
        matches!(self, Tier::B2 | Tier::B4 | Tier::B6)
    }
}

/// Steps (tool calls) a model may use: small tiers get more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaxSteps {
    pub small: u32,
    pub large: u32,
}

impl Default for MaxSteps {
    fn default() -> Self {
        Self { small: 8, large: 6 }
    }
}

impl MaxSteps {
    pub fn for_tier(&self, t: Tier) -> u32 {
        if t.is_small() {
            self.small
        } else {
            self.large
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub id: String,
    pub family: Family,
    /// Identical for every model.
    pub prompt: String,
    /// App tool names the model is offered (gateway names).
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub max_steps: MaxSteps,
    /// The task could lead a model with a terminal to touch hardware: drivers
    /// that cannot block terminal tools skip it.
    #[serde(default)]
    pub hardware_risk: bool,
    /// What a passing answer looks like, for people reading the results.
    #[serde(default)]
    pub note: String,
    pub checks: Vec<Check>,
}

impl Task {
    /// Static problems with the task (bad regex, no checks, empty prompt).
    pub fn validate(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.id.is_empty() || !self.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            out.push(format!("{}: id must be letters, digits and dashes", self.id));
        }
        if self.prompt.trim().is_empty() {
            out.push(format!("{}: empty prompt", self.id));
        }
        if self.checks.is_empty() {
            out.push(format!("{}: no checks", self.id));
        }
        for c in &self.checks {
            if let Err(e) = c.validate() {
                out.push(format!("{}: {e}", self.id));
            }
        }
        out
    }
}

/// Load every `*.json` task in `dir`, sorted by id. Fails on the first bad file.
pub fn load_tasks(dir: &Path) -> Result<Vec<Task>, String> {
    let mut tasks = Vec::new();
    let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("json") {
            continue;
        }
        let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        let t: Task = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))?;
        let problems = t.validate();
        if !problems.is_empty() {
            return Err(problems.join("; "));
        }
        tasks.push(t);
    }
    tasks.sort_by(|a, b| a.id.cmp(&b.id));
    for w in tasks.windows(2) {
        if w[0].id == w[1].id {
            return Err(format!("duplicate task id {}", w[0].id));
        }
    }
    Ok(tasks)
}

/// Keep tasks whose family is in `families` (empty = all) and id in `ids` (empty = all).
pub fn select<'a>(tasks: &'a [Task], families: &[Family], ids: &[String]) -> Vec<&'a Task> {
    tasks.iter().filter(|t| (families.is_empty() || families.contains(&t.family)) && (ids.is_empty() || ids.contains(&t.id))).collect()
}
