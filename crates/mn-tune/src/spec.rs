//! Speculative decoding: pick a small draft model for a main model.
//!
//! A draft model proposes a few tokens, the main model checks them in one
//! batch; with a good pair this speeds generation up 1.5–2.5× at no quality
//! cost. It only works when both models share a tokenizer (llama.cpp
//! refuses incompatible vocabularies), the draft is much smaller, and both
//! fit in fast memory together.
//!
//! Flags emitted (all present in the bundled llama-server b12503 `--help`):
//! `--spec-type draft-simple`, `--spec-draft-model` (`-md`),
//! `--spec-draft-n-max`, `--spec-draft-n-min`, `--spec-draft-p-min`,
//! `--spec-draft-ngl` (`-ngld`). The old `--draft-max` / `--draft-min`
//! spellings are *removed* in that build. Whether `-md` alone enables
//! drafting is not stated in the help (`--spec-type` defaults to `none`), so
//! `--spec-type draft-simple` is always passed.

use serde::{Deserialize, Serialize};

use crate::profile::param_billions;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelInfo {
    /// File name or alias (used for the tokenizer family).
    pub name: String,
    /// Path passed to `-md`.
    pub path: String,
    /// Parameters in billions; 0 = unknown (parsed from the name, else from size).
    pub params_b: f32,
    /// Size of the GGUF on disk, MiB (≈ weights in memory).
    pub file_mb: u64,
}

impl ModelInfo {
    pub fn new(name: impl Into<String>, path: impl Into<String>, params_b: f32, file_mb: u64) -> Self {
        Self { name: name.into(), path: path.into(), params_b, file_mb }
    }

    fn params(&self) -> f32 {
        if self.params_b > 0.0 {
            return self.params_b;
        }
        param_billions(&self.name).unwrap_or(self.file_mb as f32 / 600.0)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DraftChoice {
    pub draft: ModelInfo,
    /// llama-server flags to append.
    pub args: Vec<String>,
    pub reason: String,
}

/// Tokenizer family: models in the same family can draft for each other.
/// None = unknown, never paired.
///
/// Uncertain entries: Qwen3 and Qwen2.5 share the 151k vocabulary and are
/// grouped (their special-token counts differ by a handful, within
/// llama.cpp's tolerance); Qwen3.5/3.6 use a new, larger vocabulary and are
/// their own group; Gemma 4 is assumed not to match Gemma 3.
pub fn tokenizer_family(name: &str) -> Option<&'static str> {
    let n = name.to_lowercase();
    let has = |xs: &[&str]| xs.iter().any(|x| n.contains(x));
    Some(if has(&["qwen3.5", "qwen3_5", "qwen35", "qwen3.6", "qwen3_6", "qwen36"]) {
        "qwen3.5"
    } else if has(&["r1-distill-qwen", "r1_distill_qwen"]) || has(&["qwen3", "qwen2.5", "qwen2_5", "qwen2"]) {
        "qwen2"
    } else if has(&["r1-distill-llama", "r1_distill_llama"]) || has(&["llama-3", "llama3", "llama_3"]) {
        "llama3"
    } else if has(&["gemma-4", "gemma4"]) {
        "gemma4"
    } else if has(&["gemma-3", "gemma3"]) {
        "gemma3"
    } else if has(&["phi-4", "phi4"]) {
        "phi4"
    } else if has(&["phi-3", "phi3"]) {
        "phi3"
    } else if has(&["mistral-nemo", "ministral", "tekken", "mistral-small-3", "mistral-small-24"]) {
        "mistral-tekken"
    } else if has(&["mistral-7b", "mistral-v0.3", "mistral_7b"]) {
        "mistral-v3"
    } else if has(&["smollm2", "smollm3", "smollm"]) {
        "smollm"
    } else if has(&["granite-3", "granite3"]) {
        "granite3"
    } else if has(&["granite-4", "granite4"]) {
        "granite4"
    } else if has(&["gpt-oss", "gpt_oss"]) {
        "o200k-harmony"
    } else {
        return None;
    })
}

/// Memory to leave free beyond both models' weights: KV cache and compute
/// buffers for two contexts.
fn headroom_mb(main: &ModelInfo, draft: &ModelInfo) -> u64 {
    (((main.file_mb + draft.file_mb) as f64 * 0.25) as u64).max(1024)
}

/// The best draft for `main` among `candidates`, or why there is none.
///
/// Rules: same tokenizer family; the draft has at most a third of the main
/// model's parameters; `main + draft + headroom` fits in `vram_free_mb`.
/// Among the valid drafts the one closest to a tenth of the main model
/// (log scale) wins: much smaller drafts are fast but rarely accepted,
/// larger ones accepted but slow.
pub fn draft_pair_explain(main: &ModelInfo, candidates: &[ModelInfo], vram_free_mb: u64) -> Result<DraftChoice, String> {
    let Some(family) = tokenizer_family(&main.name) else {
        return Err(format!("unknown tokenizer family for `{}`", main.name));
    };
    let mut rejected = Vec::new();
    let mut valid: Vec<&ModelInfo> = Vec::new();
    for c in candidates {
        if c.path == main.path || c.name == main.name {
            continue;
        }
        if tokenizer_family(&c.name) != Some(family) {
            rejected.push(format!("{}: different tokenizer", c.name));
            continue;
        }
        if c.params() * 3.0 > main.params() {
            rejected.push(format!("{}: too large ({:.1}B vs {:.1}B main)", c.name, c.params(), main.params()));
            continue;
        }
        let need = main.file_mb + c.file_mb + headroom_mb(main, c);
        if need > vram_free_mb {
            rejected.push(format!("{}: needs {need} MiB, {vram_free_mb} MiB free", c.name));
            continue;
        }
        valid.push(c);
    }
    let target = (main.params() / 10.0).max(0.05).ln();
    let Some(best) = valid.into_iter().min_by(|a, b| (a.params().ln() - target).abs().total_cmp(&(b.params().ln() - target).abs())) else {
        return Err(if rejected.is_empty() {
            format!("no other {family} models installed")
        } else {
            format!("no usable draft: {}", rejected.join("; "))
        });
    };
    let args = vec![
        "--spec-type".to_string(),
        "draft-simple".to_string(),
        "--spec-draft-model".to_string(),
        best.path.clone(),
        "--spec-draft-n-max".to_string(),
        "16".to_string(),
        "--spec-draft-n-min".to_string(),
        "1".to_string(),
        "--spec-draft-p-min".to_string(),
        "0.75".to_string(),
        "--spec-draft-ngl".to_string(),
        "all".to_string(),
    ];
    let reason = format!(
        "{} ({:.1}B) drafts for {} ({:.1}B): same {family} tokenizer, {:.0}× smaller, {} MiB of {vram_free_mb} MiB free used",
        best.name,
        best.params(),
        main.name,
        main.params(),
        main.params() / best.params(),
        main.file_mb + best.file_mb + headroom_mb(main, best)
    );
    Ok(DraftChoice { draft: best.clone(), args, reason })
}

/// [`draft_pair_explain`] without the reason for a refusal.
pub fn draft_pair(main: &ModelInfo, candidates: &[ModelInfo], vram_free_mb: u64) -> Option<DraftChoice> {
    draft_pair_explain(main, candidates, vram_free_mb).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(name: &str, params: f32, mb: u64) -> ModelInfo {
        ModelInfo::new(name, format!("/models/{name}"), params, mb)
    }

    #[test]
    fn families() {
        assert_eq!(tokenizer_family("Qwen2.5-Coder-7B-Instruct-Q4_K_M.gguf"), Some("qwen2"));
        assert_eq!(tokenizer_family("Qwen3-8B-Q4_K_M.gguf"), Some("qwen2"));
        assert_eq!(tokenizer_family("DeepSeek-R1-Distill-Qwen-7B.gguf"), Some("qwen2"));
        assert_eq!(tokenizer_family("DeepSeek-R1-Distill-Llama-8B.gguf"), Some("llama3"));
        assert_eq!(tokenizer_family("Qwen3.5-9B-Q4_K_M.gguf"), Some("qwen3.5"));
        assert_eq!(tokenizer_family("gemma-4-E4B-it.gguf"), Some("gemma4"));
        assert_eq!(tokenizer_family("mystery.gguf"), None);
    }

    #[test]
    fn picks_a_compatible_small_draft() {
        let main = m("Qwen3.5-9B-Q4_K_M.gguf", 9.0, 5600);
        let cands = vec![
            m("Qwen3.5-2B-UD-Q4_K_XL.gguf", 2.0, 1280),
            m("Qwen3.5-0.8B-Q8_0.gguf", 0.8, 870),
            m("Qwen3.5-4B-UD-Q4_K_XL.gguf", 4.0, 2780),
            m("Llama-3.2-1B-Instruct.gguf", 1.0, 800),
            main.clone(),
        ];
        let d = draft_pair(&main, &cands, 12_000).unwrap();
        assert_eq!(d.draft.name, "Qwen3.5-0.8B-Q8_0.gguf", "closest to a tenth of 9B");
        assert!(d.args.windows(2).any(|w| w == ["--spec-draft-model", "/models/Qwen3.5-0.8B-Q8_0.gguf"]));
        assert!(d.args.windows(2).any(|w| w == ["--spec-type", "draft-simple"]));
        assert!(d.args.contains(&"--spec-draft-ngl".to_string()));
        assert!(!d.args.iter().any(|a| a == "--draft-max"), "removed in b12503");
        assert!(d.reason.contains("qwen3.5 tokenizer"));
    }

    #[test]
    fn refuses_with_reasons() {
        let main = m("Qwen3.5-9B-Q4_K_M.gguf", 9.0, 5600);
        // too big: 4B > 9B / 3
        let e = draft_pair_explain(&main, &[m("Qwen3.5-4B.gguf", 4.0, 2780)], 24_000).unwrap_err();
        assert!(e.contains("too large"), "{e}");
        // wrong tokenizer
        let e = draft_pair_explain(&main, &[m("Llama-3.2-1B-Instruct.gguf", 1.0, 800)], 24_000).unwrap_err();
        assert!(e.contains("different tokenizer"));
        // does not fit: 5600 + 1280 + headroom > 7000
        let e = draft_pair_explain(&main, &[m("Qwen3.5-2B.gguf", 2.0, 1280)], 7_000).unwrap_err();
        assert!(e.contains("MiB free"), "{e}");
        assert!(draft_pair(&main, &[m("Qwen3.5-2B.gguf", 2.0, 1280)], 9_000).is_some());
        // unknown main / nothing installed
        assert!(draft_pair_explain(&m("custom.gguf", 7.0, 4000), &[], 24_000).unwrap_err().contains("unknown tokenizer"));
        assert!(draft_pair_explain(&main, &[], 24_000).unwrap_err().contains("no other"));
    }

    #[test]
    fn params_fall_back_to_name_and_size() {
        let main = m("Meta-Llama-3.1-8B-Instruct-Q4_K_M.gguf", 0.0, 4900);
        let d = draft_pair(&main, &[m("Llama-3.2-1B-Instruct-Q4_K_M.gguf", 0.0, 800)], 10_000).unwrap();
        assert_eq!(d.draft.params(), 1.0);
        assert_eq!(ModelInfo::new("noname.gguf", "/x", 0.0, 1200).params(), 2.0);
    }
}
