//! The model slots of the test matrix on this machine.

use crate::task::Tier;
use serde::Serialize;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A GGUF run by `mn-engine` (llama.cpp).
    Engine { path: PathBuf },
    /// `claude -p --model <model>`.
    ClaudeCli { model: String },
    /// `agy -p --model <model>`.
    Agy { model: String },
    /// A tier with nothing installed yet.
    Missing,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Slot {
    /// The model reference used in results and skill cards.
    pub model_ref: String,
    pub label: String,
    pub tier: Tier,
    pub kind: Kind,
    pub installed: bool,
    pub paid: bool,
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

fn engine(model_ref: &str, label: &str, tier: Tier, path: PathBuf) -> Slot {
    let installed = path.is_file();
    Slot { model_ref: model_ref.into(), label: label.into(), tier, kind: Kind::Engine { path }, installed, paid: false }
}

/// The matrix: 2B, two 4B, the empty 6B slot, the 9B reference, Haiku and Flash.
pub fn slots() -> Vec<Slot> {
    let h = home();
    let test = h.join(".cache/mn-engine-test/models");
    let lms = h.join(".lmstudio/models/lmstudio-community");
    vec![
        engine("engine/Qwen3.5-2B:UD-Q4_K_XL", "Qwen3.5 2B", Tier::B2, test.join("unsloth/Qwen3.5-2B-GGUF/Qwen3.5-2B-UD-Q4_K_XL.gguf")),
        engine("engine/Qwen3-4B:Q4_K_M", "Qwen3 4B", Tier::B4, lms.join("Qwen3-4B-GGUF/Qwen3-4B-Q4_K_M.gguf")),
        engine("engine/gemma-4-E4B-it:Q4_K_M", "Gemma 4 E4B", Tier::B4, lms.join("gemma-4-E4B-it-GGUF/gemma-4-E4B-it-Q4_K_M.gguf")),
        Slot { model_ref: "engine/6b-slot".into(), label: "6B (none installed)".into(), tier: Tier::B6, kind: Kind::Missing, installed: false, paid: false },
        engine("engine/Qwen3.5-9B:Q4_K_M", "Qwen3.5 9B", Tier::B9, test.join("lmstudio-community/Qwen3.5-9B-GGUF/Qwen3.5-9B-Q4_K_M.gguf")),
        Slot { model_ref: "claude/haiku".into(), label: "Claude Haiku".into(), tier: Tier::CloudSmall, kind: Kind::ClaudeCli { model: "haiku".into() }, installed: crate::claude::available().is_ok(), paid: true },
        Slot { model_ref: format!("agy/{}", crate::agy::DEFAULT_MODEL), label: "Gemini Flash".into(), tier: Tier::CloudFast, kind: Kind::Agy { model: crate::agy::DEFAULT_MODEL.into() }, installed: crate::agy::available().is_ok(), paid: false },
    ]
}
