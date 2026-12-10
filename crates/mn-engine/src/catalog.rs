//! Built-in Unsloth GGUF catalog and sampling resolution (ADR 0024 §4).

use crate::gguf::GgufSampling;
use crate::settings::SamplingOverride;
use serde::{Deserialize, Serialize};

const CATALOG_JSON: &str = include_str!("catalog.json");

fn default_repeat_penalty() -> f32 {
    1.0
}

/// Allowed capability tags in the model catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogTag {
    Small,
    Coder,
    Tools,
    Vision,
    Thinking,
}

impl CatalogTag {
    /// Lowercase tag label.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Coder => "coder",
            Self::Tools => "tools",
            Self::Vision => "vision",
            Self::Thinking => "thinking",
        }
    }
}

/// Full resolved sampling parameters for a model run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sampling {
    pub temp: f32,
    pub top_p: f32,
    pub top_k: i32,
    pub min_p: f32,
    #[serde(default)]
    pub presence_penalty: f32,
    #[serde(default = "default_repeat_penalty")]
    pub repeat_penalty: f32,
}

impl Default for Sampling {
    /// Default sampling when a model is not in the catalog:
    /// `temp = 0.7, top_p = 0.8, top_k = 20, min_p = 0.0`.
    fn default() -> Self {
        Self {
            temp: 0.7,
            top_p: 0.8,
            top_k: 20,
            min_p: 0.0,
            presence_penalty: 0.0,
            repeat_penalty: 1.0,
        }
    }
}

/// One model entry in `catalog.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub id: String,
    pub name: String,
    pub repo: String,
    pub file: String,
    pub bytes: u64,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub mmproj: Option<String>,
    pub params_b: f32,
    pub moe: bool,
    pub ctx: u32,
    pub tags: Vec<CatalogTag>,
    pub sampling: Sampling,
    pub notes: String,
}

/// Return all entries from the embedded `catalog.json`.
pub fn catalog() -> Vec<CatalogEntry> {
    serde_json::from_str(CATALOG_JSON).expect("embedded catalog.json is valid")
}

/// Look up a catalog entry by its `id` (e.g. `"Qwen3.5-4B:UD-Q4_K_XL"`).
pub fn find_by_id(id: &str) -> Option<CatalogEntry> {
    catalog().into_iter().find(|e| e.id == id)
}

/// Look up a catalog entry by `(repo, file)` (case-insensitive repo match) or exact `file`.
pub fn find_by_repo_and_file(repo: &str, file: &str) -> Option<CatalogEntry> {
    let entries = catalog();
    if let Some(found) = entries
        .iter()
        .find(|e| e.repo.eq_ignore_ascii_case(repo) && e.file == file)
    {
        return Some(found.clone());
    }
    entries.into_iter().find(|e| e.file == file)
}

/// Resolve sampling parameters in increasing priority (ADR 0024 §4):
/// 1. [`Sampling::default`] (`0.7, 0.8, 20, 0.0`);
/// 2. the catalog entry's sampling;
/// 3. the model's GGUF `general.sampling.*` metadata keys;
/// 4. user overrides saved in `settings.json`.
pub fn resolve_sampling(
    catalog_sampling: Option<&Sampling>,
    gguf_sampling: Option<&GgufSampling>,
    user_override: Option<&SamplingOverride>,
) -> Sampling {
    let mut out = catalog_sampling.cloned().unwrap_or_default();

    if let Some(g) = gguf_sampling {
        if let Some(v) = g.temp {
            out.temp = v;
        }
        if let Some(v) = g.top_p {
            out.top_p = v;
        }
        if let Some(v) = g.top_k {
            out.top_k = v;
        }
        if let Some(v) = g.min_p {
            out.min_p = v;
        }
        if let Some(v) = g.presence_penalty {
            out.presence_penalty = v;
        }
        if let Some(v) = g.repeat_penalty {
            out.repeat_penalty = v;
        }
    }

    if let Some(u) = user_override {
        if let Some(v) = u.temp {
            out.temp = v;
        }
        if let Some(v) = u.top_p {
            out.top_p = v;
        }
        if let Some(v) = u.top_k {
            out.top_k = v;
        }
        if let Some(v) = u.min_p {
            out.min_p = v;
        }
        if let Some(v) = u.presence_penalty {
            out.presence_penalty = v;
        }
        if let Some(v) = u.repeat_penalty {
            out.repeat_penalty = v;
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn catalog_has_adr_entries_and_december_2026_additions_with_flags() {
        let list = catalog();
        assert_eq!(list.len(), 15);

        let moe_ids: Vec<&str> = list.iter().filter(|e| e.moe).map(|e| e.id.as_str()).collect();
        assert_eq!(
            moe_ids,
            vec![
                "gpt-oss-20b:UD-Q4_K_XL",
                "Qwen3-Coder-30B-A3B:UD-Q4_K_XL",
                "Qwen3.6-35B-A3B:UD-Q4_K_XL",
                "MiniCPM5-15B-A2.5B:Q4_K_M",
                "Inkling-2-Mini:UD-Q4_K_XL",
                "Qwen4-35B-A3B:IQ2_M",
                "Qwen4-35B-A3B:IQ4_XS",
            ]
        );

        let vision_ids: Vec<&str> = list
            .iter()
            .filter(|e| e.mmproj.as_deref() == Some("mmproj-F16.gguf") && e.tags.contains(&CatalogTag::Vision))
            .map(|e| e.id.as_str())
            .collect();
        assert_eq!(
            vision_ids,
            vec![
                "Qwen3.5-2B:UD-Q4_K_XL",
                "Qwen3.5-4B:UD-Q4_K_XL",
                "gemma-4-E4B-it:UD-Q4_K_XL",
                "Qwen3.5-9B:UD-Q4_K_XL",
                "Qwen3.6-27B:UD-Q4_K_XL",
                "Qwen3.6-35B-A3B:UD-Q4_K_XL",
                "Inkling-2-Mini:UD-Q4_K_XL",
            ]
        );

        // Single-file quants only: the puller fetches one file from the repo root.
        for e in &list {
            assert!(!e.file.contains('/') && !e.file.contains("-of-0"), "{} is split or in a subfolder", e.id);
        }
        let q4 = find_by_id("Qwen4-35B-A3B:IQ4_XS").unwrap();
        assert_eq!(q4.repo, "bartowski/Qwen4-35B-A3B-GGUF");
        assert_eq!(q4.bytes, 32_227_348_768);
        assert_eq!(q4.mmproj.as_deref(), Some("mmproj-Qwen4-35B-A3B-f16.gguf"));
        let tiny = find_by_id("MiniCPM5-1B:Q4_K_M").unwrap();
        assert!(tiny.tags.contains(&CatalogTag::Small) && tiny.bytes < 1_000_000_000);

        let coder = find_by_id("Qwen3-Coder-30B-A3B:UD-Q4_K_XL").unwrap();
        assert_eq!(coder.sampling.repeat_penalty, 1.05);
        assert_eq!(coder.bytes, 17_665_334_432);
    }

    #[test]
    fn sampling_priority_chain_defaults_catalog_gguf_user() {
        // 1. Defaults only.
        let s0 = resolve_sampling(None, None, None);
        assert_eq!(
            s0,
            Sampling {
                temp: 0.7,
                top_p: 0.8,
                top_k: 20,
                min_p: 0.0,
                presence_penalty: 0.0,
                repeat_penalty: 1.0,
            }
        );

        // 2. Catalog overrides defaults.
        let cat = Sampling {
            temp: 1.0,
            top_p: 0.95,
            top_k: 64,
            min_p: 0.0,
            presence_penalty: 1.5,
            repeat_penalty: 1.0,
        };
        let s1 = resolve_sampling(Some(&cat), None, None);
        assert_eq!(s1, cat);

        // 3. GGUF metadata overrides catalog where present.
        let gguf = GgufSampling {
            temp: Some(0.6),
            top_p: None,
            top_k: Some(30),
            min_p: Some(0.05),
            presence_penalty: None,
            repeat_penalty: None,
            extra: BTreeMap::new(),
        };
        let s2 = resolve_sampling(Some(&cat), Some(&gguf), None);
        assert_eq!(s2.temp, 0.6);
        assert_eq!(s2.top_p, 0.95);
        assert_eq!(s2.top_k, 30);
        assert_eq!(s2.min_p, 0.05);
        assert_eq!(s2.presence_penalty, 1.5);

        // 4. User override wins over GGUF metadata and catalog.
        let user = SamplingOverride {
            temp: Some(0.2),
            top_p: Some(0.9),
            top_k: None,
            min_p: None,
            presence_penalty: Some(0.5),
            repeat_penalty: Some(1.1),
        };
        let s3 = resolve_sampling(Some(&cat), Some(&gguf), Some(&user));
        assert_eq!(s3.temp, 0.2);
        assert_eq!(s3.top_p, 0.9);
        assert_eq!(s3.top_k, 30);
        assert_eq!(s3.min_p, 0.05);
        assert_eq!(s3.presence_penalty, 0.5);
        assert_eq!(s3.repeat_penalty, 1.1);
    }
}
