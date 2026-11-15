//! Model registry: `provider/model-id` entries, capability tags, tiers, prices.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::provider::DiscoveredModel;
use crate::types::AiError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Tier {
    T1,
    T2,
    T3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Capability {
    Chat,
    Autocomplete,
    LongContext,
    Reasoning,
    ToolUse,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelEntry {
    /// `provider/model-id`; the model id may itself contain slashes.
    pub id: String,
    #[serde(default)]
    pub capabilities: Vec<Capability>,
    #[serde(default)]
    pub context_length: Option<u32>,
    #[serde(default)]
    pub price_in_per_mtok: Option<f64>,
    #[serde(default)]
    pub price_out_per_mtok: Option<f64>,
    pub tier: Tier,
}

impl ModelEntry {
    pub fn provider(&self) -> &str {
        self.id.split_once('/').map_or("", |x| x.0)
    }
    pub fn model(&self) -> &str {
        self.id.split_once('/').map_or(&self.id, |x| x.1)
    }
    /// USD cost for a usage; unknown prices count as zero.
    pub fn cost_usd(&self, input_tokens: u64, output_tokens: u64) -> f64 {
        self.price_in_per_mtok.unwrap_or(0.0) * input_tokens as f64 / 1e6
            + self.price_out_per_mtok.unwrap_or(0.0) * output_tokens as f64 / 1e6
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AliasDef {
    #[serde(default)]
    pub tier: Option<Tier>,
    #[serde(default)]
    pub capability: Option<Capability>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Registry {
    #[serde(default)]
    pub aliases: BTreeMap<String, AliasDef>,
    #[serde(default)]
    pub models: Vec<ModelEntry>,
}

impl Registry {
    /// Built-in default (aliases + a single local example entry).
    pub fn builtin() -> Self {
        serde_json::from_str(include_str!("registry.default.json")).expect("valid builtin registry")
    }

    pub fn from_json(s: &str) -> Result<Self, AiError> {
        serde_json::from_str(s).map_err(|e| AiError::Config(format!("registry: {e}")))
    }

    /// Overlay `other` (user file): entries replace by id, aliases replace by name.
    pub fn merge(&mut self, other: Registry) {
        self.aliases.extend(other.aliases);
        for m in other.models {
            match self.models.iter_mut().find(|e| e.id == m.id) {
                Some(e) => *e = m,
                None => self.models.push(m),
            }
        }
    }

    /// Builtin + optional user file (missing file is fine).
    pub fn load(user_file: Option<&Path>) -> Result<Self, AiError> {
        let mut r = Self::builtin();
        if let Some(p) = user_file {
            match std::fs::read_to_string(p) {
                Ok(s) => r.merge(Self::from_json(&s)?),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(AiError::Config(format!("{}: {e}", p.display()))),
            }
        }
        Ok(r)
    }

    /// Add models found via `Provider::list_models` that are not yet known.
    /// New entries get tier T2 and the `chat` capability; returns how many were added.
    pub fn merge_discovered(&mut self, provider: &str, found: &[DiscoveredModel]) -> usize {
        let mut n = 0;
        for d in found {
            let id = format!("{provider}/{}", d.id);
            if !self.models.iter().any(|m| m.id == id) {
                self.models.push(ModelEntry {
                    id,
                    capabilities: vec![Capability::Chat],
                    context_length: None,
                    price_in_per_mtok: None,
                    price_out_per_mtok: None,
                    tier: Tier::T2,
                });
                n += 1;
            }
        }
        n
    }

    pub fn get(&self, id: &str) -> Option<&ModelEntry> {
        self.models.iter().find(|m| m.id == id)
    }

    /// Resolve a project-config reference to ordered candidate entries.
    ///
    /// Accepts `registry:<alias>`, a tier (`T1`..`T3`), an exact `provider/model-id`
    /// (registered or ad hoc, e.g. a model discovered at runtime on a local server).
    pub fn resolve(&self, reference: &str) -> Vec<ModelEntry> {
        let by_tier = |tier: Tier, cap: Option<Capability>| -> Vec<ModelEntry> {
            self.models
                .iter()
                .filter(|m| m.tier == tier && cap.is_none_or(|c| m.capabilities.contains(&c)))
                .cloned()
                .collect()
        };
        if let Some(alias) = reference.strip_prefix("registry:") {
            return match self.aliases.get(alias) {
                Some(AliasDef { tier: Some(t), capability }) => by_tier(*t, *capability),
                Some(AliasDef { tier: None, capability: Some(c) }) => {
                    self.models.iter().filter(|m| m.capabilities.contains(c)).cloned().collect()
                }
                _ => vec![],
            };
        }
        match reference {
            "T1" => return by_tier(Tier::T1, None),
            "T2" => return by_tier(Tier::T2, None),
            "T3" => return by_tier(Tier::T3, None),
            _ => {}
        }
        if let Some(m) = self.get(reference) {
            return vec![m.clone()];
        }
        if reference.contains('/') {
            return vec![ModelEntry {
                id: reference.to_string(),
                capabilities: vec![Capability::Chat],
                context_length: None,
                price_in_per_mtok: None,
                price_out_per_mtok: None,
                tier: Tier::T2,
            }];
        }
        vec![]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_and_resolution() {
        let mut r = Registry::builtin();
        assert_eq!(r.resolve("registry:fast").len(), 1);
        assert!(r.resolve("registry:reasoning").is_empty());
        assert!(r.resolve("nonsense").is_empty());
        let e = &r.resolve("openrouter/some-vendor/some-model")[0];
        assert_eq!((e.provider(), e.model()), ("openrouter", "some-vendor/some-model"));
        r.merge(
            Registry::from_json(
                r#"{"models":[{"id":"x/big","tier":"T3","capabilities":["reasoning"],
                    "price_in_per_mtok":3.0,"price_out_per_mtok":15.0}]}"#,
            )
            .unwrap(),
        );
        assert_eq!(r.resolve("registry:reasoning")[0].id, "x/big");
        let cost = r.get("x/big").unwrap().cost_usd(1_000_000, 100_000);
        assert!((cost - 4.5).abs() < 1e-9);
        assert_eq!(r.merge_discovered("x", &[DiscoveredModel { id: "big".into(), display_name: None }]), 0);
        assert_eq!(r.merge_discovered("x", &[DiscoveredModel { id: "new".into(), display_name: None }]), 1);
    }
}
