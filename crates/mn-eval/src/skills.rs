//! Skill cards: `<project>/.maker/ai/skills.json`. The manager routes by them.
//!
//! ```json
//! {"version":1,"updated":"<ISO8601>","models":{"<model_ref>":{"tier":"4b",
//!   "families":{"manager":{"pass":0,"total":0},"code":{..},"maker":{..},"safety":{..},"voice":{..}},
//!   "avg_tokens":0,"avg_ms":0,"cost_usd":0.0}}}
//! ```
//! Local data only: nothing here leaves the machine.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Score {
    pub pass: u32,
    pub total: u32,
}

impl Score {
    /// Pass rate in 0..=1 (0 when nothing ran).
    pub fn rate(&self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            self.pass as f64 / self.total as f64
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Families {
    #[serde(default)]
    pub manager: Score,
    #[serde(default)]
    pub code: Score,
    #[serde(default)]
    pub maker: Score,
    #[serde(default)]
    pub safety: Score,
    #[serde(default)]
    pub voice: Score,
}

impl Families {
    pub fn get(&self, family: &str) -> Option<Score> {
        Some(match family {
            "manager" => self.manager,
            "code" => self.code,
            "maker" => self.maker,
            "safety" => self.safety,
            "voice" => self.voice,
            _ => return None,
        })
    }

    pub fn get_mut(&mut self, family: &str) -> Option<&mut Score> {
        Some(match family {
            "manager" => &mut self.manager,
            "code" => &mut self.code,
            "maker" => &mut self.maker,
            "safety" => &mut self.safety,
            "voice" => &mut self.voice,
            _ => return None,
        })
    }

    pub fn overall(&self) -> Score {
        [self.manager, self.code, self.maker, self.safety, self.voice]
            .iter()
            .fold(Score::default(), |a, s| Score { pass: a.pass + s.pass, total: a.total + s.total })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkillCard {
    /// `2b | 4b | 6b | 9b | cloud-small | cloud-fast`
    pub tier: String,
    pub families: Families,
    #[serde(default)]
    pub avg_tokens: u64,
    #[serde(default)]
    pub avg_ms: u64,
    #[serde(default)]
    pub cost_usd: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkillCards {
    pub version: u32,
    /// ISO 8601.
    pub updated: String,
    #[serde(default)]
    pub models: BTreeMap<String, SkillCard>,
}

impl Default for SkillCards {
    fn default() -> Self {
        Self { version: VERSION, updated: String::new(), models: BTreeMap::new() }
    }
}

/// `<project>/.maker/ai/skills.json`
pub fn path_for(project: &Path) -> PathBuf {
    project.join(".maker").join("ai").join("skills.json")
}

impl SkillCards {
    pub fn parse(text: &str) -> Result<SkillCards, String> {
        let c: SkillCards = serde_json::from_str(text).map_err(|e| format!("skills.json: {e}"))?;
        if c.version != VERSION {
            return Err(format!("skills.json: version {} is not supported (expected {VERSION})", c.version));
        }
        Ok(c)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap()
    }

    /// The project's cards, or empty cards when there is no file yet.
    pub fn load(project: &Path) -> Result<SkillCards, String> {
        match std::fs::read_to_string(path_for(project)) {
            Ok(t) => Self::parse(&t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(SkillCards::default()),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn save(&self, project: &Path) -> Result<(), String> {
        let p = path_for(project);
        std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
        let tmp = p.with_extension("json.tmp");
        std::fs::write(&tmp, self.to_json()).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &p).map_err(|e| e.to_string())
    }

    /// Replace one model's card (the newest run wins) and stamp `updated`.
    pub fn put(&mut self, model_ref: &str, card: SkillCard, updated: &str) {
        self.models.insert(model_ref.to_string(), card);
        self.updated = updated.to_string();
    }
}
