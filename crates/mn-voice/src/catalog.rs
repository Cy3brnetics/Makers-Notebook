//! The Piper voice catalogue: every voice in huggingface.co/rhasspy/piper-voices
//! with its language, quality and download size, from the repo's
//! `voices.json`. Installing one voice goes through the per-folder tree API
//! and [`crate::download::piper_voice_plan_from_hf`], so the model is checked
//! against its LFS SHA-256 and the config against its git blob id. The
//! catalogue's own sizes are cross-checked against that plan.
//!
//! Pure: the shell fetches the JSON and passes it in.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::download::{human_size, piper_voice_plan_from_hf, voices_dir, DownloadPlan, HF_VOICES};
use crate::tts::valid_voice_id;
use crate::{Result, VoiceError};

/// `voices.json` at the repo root (about 250 kB).
pub const CATALOG_URL: &str = "https://huggingface.co/rhasspy/piper-voices/resolve/main/voices.json";
/// Tree listing of one voice folder: `{CATALOG_TREE_API}/<folder>`.
pub const CATALOG_TREE_API: &str = crate::download::HF_VOICES_API;
/// Refuse catalogue documents larger than this.
pub const MAX_CATALOG_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CatalogVoice {
    /// e.g. `en_GB-alan-medium`
    pub id: String,
    /// Speaker name, e.g. `alan`
    pub name: String,
    /// e.g. `en_GB`
    pub language: String,
    /// e.g. `English`
    pub language_name: String,
    /// e.g. `Great Britain`
    pub country: String,
    /// `x_low`, `low`, `medium` or `high`
    pub quality: String,
    pub speakers: u32,
    /// Model + config, in bytes (shown before any download).
    pub size: u64,
    pub size_human: String,
    /// Folder in the repo, e.g. `en/en_GB/alan/medium`.
    pub folder: String,
    /// A sample clip on Hugging Face (not downloaded by the app).
    pub sample_url: String,
    #[serde(default)]
    pub installed: bool,
}

#[derive(Deserialize)]
struct RawVoice {
    key: String,
    name: String,
    language: RawLang,
    quality: String,
    #[serde(default)]
    num_speakers: u32,
    files: std::collections::BTreeMap<String, RawFile>,
}
#[derive(Deserialize)]
struct RawLang {
    code: String,
    #[serde(default)]
    name_english: String,
    #[serde(default)]
    country_english: String,
}
#[derive(Deserialize)]
struct RawFile {
    size_bytes: u64,
}

const QUALITIES: [&str; 4] = ["x_low", "low", "medium", "high"];

fn safe_folder(f: &str) -> bool {
    !f.is_empty() && f.len() <= 128 && f.split('/').all(|seg| !seg.is_empty() && seg != ".." && seg != "." && seg.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')))
}

/// Parse `voices.json`. Entries with odd ids, folders or sizes are skipped.
/// Sorted by language, then name, then quality.
pub fn parse_catalog(json: &str) -> Result<Vec<CatalogVoice>> {
    if json.len() > MAX_CATALOG_BYTES {
        return Err(VoiceError::Metadata("catalogue too large".into()));
    }
    let raw: std::collections::BTreeMap<String, RawVoice> = serde_json::from_str(json).map_err(|e| VoiceError::Metadata(e.to_string()))?;
    let mut out: Vec<CatalogVoice> = raw
        .into_values()
        .filter_map(|v| {
            if !valid_voice_id(&v.key) || !QUALITIES.contains(&v.quality.as_str()) {
                return None;
            }
            let onnx_name = format!("{}.onnx", v.key);
            let (onnx_path, onnx) = v.files.iter().find(|(p, _)| p.rsplit('/').next() == Some(onnx_name.as_str()))?;
            let json = v.files.get(&format!("{onnx_path}.json"))?;
            let folder = onnx_path.rsplit_once('/')?.0.to_string();
            if !safe_folder(&folder) || onnx.size_bytes == 0 || onnx.size_bytes > 500_000_000 {
                return None;
            }
            let size = onnx.size_bytes + json.size_bytes;
            Some(CatalogVoice {
                sample_url: format!("{HF_VOICES}/{folder}/samples/speaker_0.mp3"),
                id: v.key,
                name: v.name,
                language: v.language.code,
                language_name: v.language.name_english,
                country: v.language.country_english,
                quality: v.quality,
                speakers: v.num_speakers.max(1),
                size,
                size_human: human_size(size),
                folder,
                installed: false,
            })
        })
        .collect();
    out.sort_by(|a, b| {
        (a.language.as_str(), a.name.as_str(), QUALITIES.iter().position(|q| *q == a.quality)).cmp(&(b.language.as_str(), b.name.as_str(), QUALITIES.iter().position(|q| *q == b.quality)))
    });
    Ok(out)
}

/// Mark voices whose model and config are already in `<app_data>/voice/voices`.
pub fn mark_installed(app_data: &Path, voices: &mut [CatalogVoice]) {
    let dir = voices_dir(app_data);
    for v in voices.iter_mut() {
        v.installed = dir.join(format!("{}.onnx", v.id)).is_file() && dir.join(format!("{}.onnx.json", v.id)).is_file();
    }
}

pub fn find<'a>(voices: &'a [CatalogVoice], id: &str) -> Option<&'a CatalogVoice> {
    voices.iter().find(|v| v.id == id)
}

/// The verified download plan for one catalogue voice, from the live tree
/// listing of its folder. Refused when the listing disagrees with the
/// catalogue's size (a changed or tampered file).
pub fn plan_voice(app_data: &Path, voice: &CatalogVoice, tree_json: &str) -> Result<DownloadPlan> {
    let plan = piper_voice_plan_from_hf(app_data, &voice.folder, tree_json)?;
    if plan.id != format!("voice:{}", voice.id) {
        return Err(VoiceError::Metadata(format!("the folder holds {}, not {}", plan.id, voice.id)));
    }
    if plan.total_bytes != voice.size {
        return Err(VoiceError::Verify { name: voice.id.clone(), expected: format!("{} bytes", voice.size), actual: format!("{} bytes", plan.total_bytes) });
    }
    Ok(plan)
}

/// Languages in the catalogue with their voice counts, for the filter.
pub fn languages(voices: &[CatalogVoice]) -> Vec<(String, String, usize)> {
    let mut out: Vec<(String, String, usize)> = Vec::new();
    for v in voices {
        match out.iter_mut().find(|(c, _, _)| *c == v.language) {
            Some(e) => e.2 += 1,
            None => out.push((v.language.clone(), format!("{} ({})", v.language_name, v.country), 1)),
        }
    }
    out
}
